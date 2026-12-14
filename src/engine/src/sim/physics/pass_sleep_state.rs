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
//! So does a body that lost a contact in the pass: rapier strong-wakes the bodies a removed
//! collider touched (a support unloaded or picked up from under them), and an armed timer given
//! back would let the island sleep take the body in the air.
//!
//! A contact the pass found new keeps the reset too when it holds the body inside a static
//! collider (see [`NEW_OVERLAP_TOLERANCE`]): the zero-time step pushes a body out of a collider
//! that streamed in only from about 0.05 u deep, below that it would sleep inside it, while the
//! solver of a real step pushes it out. Other new contacts do not count. A body that touched
//! nothing before the pass meets its surroundings for the first time, as a freshly spawned
//! ragdoll does, whose authored pose may sit in its floor. A new contact with a dynamic body
//! puts both in one island, which stays awake unless that body is ready to sleep too, as a
//! frozen ragdoll spawned against it is.

use std::ops::Range;

use glam::Vec3;
use rapier3d::prelude::{
    Collider, ColliderHandle, ContactPair, PhysicsWorld, RigidBody, RigidBodyHandle,
};

use super::touching_pairs;
use crate::sim::dynamic_body::is_at_rest;

/// How deep a new static collider may hold a resting body, in metres, before the body is left
/// awake to be pushed out. One millimetre: flush neighbours stay asleep, a visible overlap does
/// not.
const NEW_OVERLAP_TOLERANCE: f32 = 0.001;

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
    /// The collider pairs the recorded bodies were in contact through, one run per body, in one
    /// buffer rather than one allocation per body that rests on something.
    touching: Vec<(ColliderHandle, ColliderHandle)>,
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
                .extend(touching_pairs(world, rb).map(|pair| (pair.collider1, pair.collider2)));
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
    /// fell asleep, was set moving or had its contacts changed by the pass is skipped.
    pub fn restore(self, world: &mut PhysicsWorld) {
        let length_unit = world.integration_parameters.length_unit;
        for body in &self.bodies {
            let still_resting = world.bodies.get(body.handle).is_some_and(|rb| {
                !rb.is_sleeping()
                    && is_at_rest(rb, length_unit)
                    && self.contacts_unchanged(world, body, rb)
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

    /// Whether `rb` still touches through every pair it touched before the pass and gained no
    /// deep contact with a static collider it did not touch before (see the module docs); a
    /// collider removed since, or replaced by one under a new handle, is not among its pairs. It
    /// walks only the body's own pairs: a lookup by collider pair would scan the adjacency of
    /// the pair's first collider, which is the shared support (terrain, a large mesh) when that
    /// was created first.
    fn contacts_unchanged(&self, world: &PhysicsWorld, body: &RestingBody, rb: &RigidBody) -> bool {
        let before = &self.touching[body.touching.clone()];
        let allowed_depth = NEW_OVERLAP_TOLERANCE * world.integration_parameters.length_unit;
        let mut kept = 0;
        for pair in touching_pairs(world, rb) {
            if before.iter().any(|&touched| is_pair(pair, touched)) {
                kept += 1;
            } else if !before.is_empty() && pierces_from_static(world, rb, pair, allowed_depth) {
                return false;
            }
        }
        kept == before.len()
    }
}

fn is_ready_to_sleep(rb: &RigidBody, length_unit: f32) -> bool {
    rb.is_dynamic()
        && !rb.is_sleeping()
        && rb.activation().is_eligible_for_sleep()
        && is_at_rest(rb, length_unit)
}

fn is_pair(pair: &ContactPair, (collider1, collider2): (ColliderHandle, ColliderHandle)) -> bool {
    (pair.collider1, pair.collider2) == (collider1, collider2)
        || (pair.collider1, pair.collider2) == (collider2, collider1)
}

/// Whether `pair` holds `rb` deeper than `allowed_depth` in a collider no dynamic body carries.
fn pierces_from_static(
    world: &PhysicsWorld,
    rb: &RigidBody,
    pair: &ContactPair,
    allowed_depth: f32,
) -> bool {
    let other = if rb.colliders().contains(&pair.collider1) {
        pair.collider2
    } else {
        pair.collider1
    };
    let other_is_dynamic = world
        .colliders
        .get(other)
        .and_then(Collider::parent)
        .and_then(|parent| world.bodies.get(parent))
        .is_some_and(RigidBody::is_dynamic);
    !other_is_dynamic
        && pair
            .find_deepest_contact()
            .is_some_and(|(_, contact)| -contact.dist > allowed_depth)
}
