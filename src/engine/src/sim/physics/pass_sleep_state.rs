//! The sleep state a zero-time contact pass must not disturb.
//!
//! A pipeline step with `dt = 0` updates every awake body's sleep timer as if it had moved: rapier
//! compares the step's pose drift against `threshold * dt`, which is 0 (or NaN for an infinite
//! threshold), so the timer resets. The solver also gives overlapping bodies push-out velocities
//! although nothing integrates. A frozen ragdoll, whose timers are preset so its island sleeps in
//! its first step, would then miss its gravity-free fold and collapse from its authored pose.
//!
//! The invariant: a body that was ready to sleep and is still at rest after the pass keeps its
//! timer and velocities as it was. A body the pass set moving, such as one a newly inserted
//! collider overlaps, keeps the pass's result: its push-out velocity must survive, and its timer
//! stays reset, or the island would sleep it inside the collider at the start of the next step.

use glam::Vec3;
use rapier3d::prelude::{PhysicsWorld, RigidBody, RigidBodyHandle};

use crate::sim::dynamic_body::is_at_rest;

struct RestingBody {
    handle: RigidBodyHandle,
    time_since_can_sleep: f32,
    linvel: Vec3,
    angvel: Vec3,
}

/// The awake bodies that were ready to sleep before a zero-time step, as they were.
pub(super) struct PassSleepState {
    bodies: Vec<RestingBody>,
}

impl PassSleepState {
    /// Every awake dynamic body that is sleep-eligible and at rest. The walk covers all bodies,
    /// not only rapier's active set: bodies inserted since the last step are in no island yet,
    /// and freshly spawned ragdolls are exactly those. A body pushed since it became
    /// eligible is left out: keeping its armed timer would let the island sleep take it
    /// before it moves.
    pub fn of_resting_bodies(world: &PhysicsWorld) -> Self {
        let length_unit = world.integration_parameters.length_unit;
        let bodies = world
            .bodies
            .iter()
            .filter(|(_, rb)| is_ready_to_sleep(rb, length_unit))
            .map(|(handle, rb)| RestingBody {
                handle,
                time_since_can_sleep: rb.activation().time_since_can_sleep,
                linvel: rb.linvel(),
                angvel: rb.angvel(),
            })
            .collect();
        Self { bodies }
    }

    /// Gives the recorded bodies their timer and velocities back. A body that left the world,
    /// fell asleep or was set moving by the pass is skipped.
    pub fn restore(self, world: &mut PhysicsWorld) {
        let length_unit = world.integration_parameters.length_unit;
        for body in self.bodies {
            let Some(rb) = world
                .bodies
                .get_mut(body.handle)
                .filter(|rb| !rb.is_sleeping() && is_at_rest(rb, length_unit))
            else {
                continue;
            };
            rb.activation_mut().time_since_can_sleep = body.time_since_can_sleep;
            rb.set_linvel(body.linvel, false);
            rb.set_angvel(body.angvel, false);
        }
    }
}

fn is_ready_to_sleep(rb: &RigidBody, length_unit: f32) -> bool {
    rb.is_dynamic()
        && !rb.is_sleeping()
        && rb.activation().is_eligible_for_sleep()
        && is_at_rest(rb, length_unit)
}
