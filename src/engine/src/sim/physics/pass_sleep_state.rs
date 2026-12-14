//! The sleep state a zero-time contact pass must not disturb.
//!
//! A pipeline step with `dt = 0` updates every awake body's sleep timer as if it had moved: rapier
//! compares the step's pose drift against `threshold * dt`, which is 0 (or NaN for an infinite
//! threshold), so the timer resets. The solver also gives overlapping bodies push-out velocities
//! although nothing integrates. A frozen ragdoll, whose timers are preset so its island sleeps in
//! its first step, would then miss its gravity-free fold and collapse from its authored pose.
//!
//! The rule: a body that was ready to sleep keeps its timer and velocities through the pass if it
//! is still at rest after it and still touches everything it touched before. A body the pass set
//! moving keeps its push-out velocity and its reset timer, or the island would sleep it inside
//! the collider; a body that lost a contact keeps the reset rapier's strong wake gave it, or the
//! island would sleep it in the air. Contacts the pass found new do not count, because a freshly
//! spawned ragdoll meets its surroundings for the first time in the pass.
//!
//! Known limit: the zero-time step pushes a body out of a newly loaded static collider only from
//! about 0.05 u deep from the side and about 0.065 u from below (measured with a crate against a
//! box), so a resting body overlapped less than that sleeps inside it. That is
//! accepted: a body cannot tell a collider that streamed into it from one it was authored
//! against, and blocking the restore on such overlaps collapses frozen ragdolls near a streaming
//! border, while a prop a few millimetres inside a wall is not visible.

use std::ops::Range;

use glam::Vec3;
use rapier3d::data::Index;
use rapier3d::prelude::{ContactPair, PhysicsWorld, RigidBody, RigidBodyHandle};

use super::touching_pairs;
use crate::sim::dynamic_body::is_at_rest;

struct RestingBody {
    handle: RigidBodyHandle,
    time_since_can_sleep: f32,
    linvel: Vec3,
    angvel: Vec3,
    /// Where the pairs this body touched lie in [`PassSleepState::touching`].
    touching: Range<usize>,
}

/// The awake bodies that were ready to sleep before a zero-time step, as they were.
pub(super) struct PassSleepState {
    bodies: Vec<RestingBody>,
    /// The collider pairs the recorded bodies were in contact through, as [`pair_key`]s: one
    /// sorted run per body, in one buffer rather than one allocation per body that rests on
    /// something.
    touching: Vec<PairKey>,
}

impl PassSleepState {
    /// Every awake dynamic body that is sleep-eligible and at rest. The walk covers all bodies,
    /// not only rapier's active set: bodies inserted since the last step are in no island yet,
    /// and freshly spawned ragdolls are exactly those. A body pushed since it became
    /// eligible is left out: keeping its armed timer would let the island sleep take it
    /// before it moves.
    pub fn of_resting_bodies(world: &PhysicsWorld) -> Self {
        let length_unit = world.integration_parameters.length_unit;
        let mut state = Self {
            bodies: Vec::new(),
            touching: Vec::new(),
        };
        let ready = world
            .bodies
            .iter()
            .filter(|(_, rb)| is_ready_to_sleep(rb, length_unit));
        for (handle, rb) in ready {
            let start = state.touching.len();
            state
                .touching
                .extend(touching_pairs(world, rb).map(pair_key));
            state.touching[start..].sort_unstable();
            state.bodies.push(RestingBody {
                handle,
                time_since_can_sleep: rb.activation().time_since_can_sleep,
                linvel: rb.linvel(),
                angvel: rb.angvel(),
                touching: start..state.touching.len(),
            });
        }
        state
    }

    /// Gives the recorded bodies their timer and velocities back. A body that left the world,
    /// fell asleep, was set moving or lost a contact in the pass is skipped.
    pub fn restore(self, world: &mut PhysicsWorld) {
        let length_unit = world.integration_parameters.length_unit;
        for body in &self.bodies {
            let still_resting = world.bodies.get(body.handle).is_some_and(|rb| {
                !rb.is_sleeping()
                    && is_at_rest(rb, length_unit)
                    && self.kept_its_contacts(world, body, rb)
            });
            if !still_resting {
                continue;
            }
            let rb = &mut world.bodies[body.handle];
            rb.activation_mut().time_since_can_sleep = body.time_since_can_sleep;
            rb.set_linvel(body.linvel, false);
            rb.set_angvel(body.angvel, false);
        }
    }

    /// Whether `rb` still touches through every pair it touched before the pass; a collider
    /// removed since, or replaced by one under a new handle, is not among its pairs. It walks
    /// only the body's own pairs and searches the sorted run of each, so it costs the body's own
    /// degree: a lookup by collider pair would scan the adjacency of the pair's first collider,
    /// the shared support (terrain, a large mesh) when that was created first, and a scan of the
    /// run per pair is quadratic for a body many others rest on.
    fn kept_its_contacts(&self, world: &PhysicsWorld, body: &RestingBody, rb: &RigidBody) -> bool {
        let before = &self.touching[body.touching.clone()];
        let kept = touching_pairs(world, rb)
            .filter(|pair| before.binary_search(&pair_key(pair)).is_ok())
            .count();
        kept == before.len()
    }
}

fn is_ready_to_sleep(rb: &RigidBody, length_unit: f32) -> bool {
    rb.is_dynamic()
        && !rb.is_sleeping()
        && rb.activation().is_eligible_for_sleep()
        && is_at_rest(rb, length_unit)
}

/// The two colliders of a pair, the lower handle first, so that a pair compares equal whichever
/// way rapier oriented it.
type PairKey = (Index, Index);

fn pair_key(pair: &ContactPair) -> PairKey {
    let (first, second) = (pair.collider1.0, pair.collider2.0);
    (first.min(second), first.max(second))
}
