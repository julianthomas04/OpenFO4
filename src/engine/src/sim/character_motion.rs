//! Capsule movement over the static scene, shared by every kinematic character: the
//! collide-and-slide with its step limit, the point the capsule rests on, and the glue back onto
//! the ground after a tick that walked off it. The shape and the limits are the caller's; the
//! player's own values live with the player.

use glam::{Quat, Vec3};
use rapier3d::control::{
    CharacterAutostep, CharacterLength, EffectiveCharacterMovement, KinematicCharacterController,
};
use rapier3d::parry::query::details::ShapeCastOptions;
use rapier3d::prelude::*;

use super::collider_user_data::REF_BITS;
use super::mirror::mover_scene_query_filter;
use super::mover_scene::MoverScene;
use super::physics::PhysicsContext;

/// Gravity while rising, 9.8 m/s² at 1 unit ≈ 14.3 cm.
pub(super) const GRAVITY: f32 = 68.59;
/// Gravity while falling: the rise gravity scaled by the vanilla `fInAirFallingCharGravityMult`
/// default of 1.85. The step fires at zero vertical velocity, so there is no visible kink.
pub(super) const GRAVITY_FALL: f32 = 126.89;
/// Terminal velocity: engine safety net, no vanilla equivalent found (~29 m/s, reached after
/// ~1.6 s of free fall).
pub(super) const MAX_FALL_SPEED: f32 = 200.0;
/// The controller's `normal_nudge_factor`: the nudge along the normal of a surface the character
/// touches, which lifts a character resting on the ground on every move.
pub(super) const NORMAL_NUDGE_FACTOR: f32 = 1.0e-4;

/// The collision capsule of a character, the same in every posture. It lies in the frame of the
/// body position: the straight segment between the rounded ends, as it stands at yaw 0 (the body
/// turns it about the vertical axis). An upright capsule is centred on the body position, so the
/// player's is [`CharacterShape::upright`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CharacterShape {
    segment: [Vec3; 2],
    radius: f32,
    /// How far the lowest point of the capsule lies below the body position.
    reach_below: f32,
}

impl CharacterShape {
    /// A capsule standing on its soles, `height` from soles to crown with the rounded ends included.
    pub const fn upright(height: f32, radius: f32) -> Self {
        let half_segment = height / 2.0 - radius;
        Self {
            segment: [
                Vec3::new(0.0, -half_segment, 0.0),
                Vec3::new(0.0, half_segment, 0.0),
            ],
            radius,
            reach_below: height / 2.0,
        }
    }

    /// A capsule of any orientation: the segment from `a` to `b` in the frame of the body
    /// position, rounded by `radius`.
    pub fn oriented(a: Vec3, b: Vec3, radius: f32) -> Self {
        Self {
            segment: [a, b],
            radius,
            reach_below: radius - a.y.min(b.y),
        }
    }

    pub const fn radius(&self) -> f32 {
        self.radius
    }

    /// The ends of the straight segment, in the frame of the body position at yaw 0.
    pub const fn segment(&self) -> [Vec3; 2] {
        self.segment
    }

    /// How far the capsule reaches from the body position in any horizontal direction: the
    /// farther end of the segment from the vertical axis, rounded. A body turns about that axis,
    /// so this holds at every yaw.
    pub fn horizontal_reach(&self) -> f32 {
        let [a, b] = self.segment;
        a.x.hypot(a.z).max(b.x.hypot(b.z)) + self.radius
    }

    /// The end of the segment whose rounded end is the lower one.
    fn lower_end(&self) -> Vec3 {
        let [a, b] = self.segment;
        if a.y <= b.y { a } else { b }
    }
}

/// How a character moves through the static scene, in engine units and radians.
#[derive(Copy, Clone, Debug)]
pub struct MotionLimits {
    /// Gap the controller preserves around the capsule (safe-margin analog).
    pub offset: f32,
    /// Highest collision top above the soles the character is lifted onto.
    pub step_up: f32,
    /// Free depth the autostep needs on top of an edge.
    pub step_min_width: f32,
    /// Steepest slope the character climbs.
    pub max_slope_climb: f32,
    /// Shallowest slope the character slides down.
    pub min_slope_slide: f32,
    /// How far below the capsule the controller snaps it onto the ground.
    pub snap_len: f32,
    /// How far a tick that walked off the ground casts down to glue the capsule back onto a
    /// walkable surface.
    pub ground_stick_reach: f32,
}

/// Height of the capsule centre above the soles: half the height plus the controller gap.
pub(super) const fn center_above_feet(height: f32, offset: f32) -> f32 {
    height / 2.0 + offset
}

/// What the character stood on after a step, as the next step's autostep limit needs it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Resting {
    /// How far the capsule floated above resting on the ground, see [`StaticFooting`]. Zero on a
    /// dynamic support or without a walkable footing.
    pub float_above_rest: f32,
    /// Height of the surface point the character stands on.
    pub footing_height: f32,
}

/// What a character's vertical motion and its contact with the ground carry from one step to the
/// next. The player and every NPC body keep one and move it through the same glue: [`Footing::fall`]
/// before the collide-and-slide, [`Footing::settle`] after it.
#[derive(Copy, Clone, Debug)]
pub(super) struct Footing {
    pub vertical_vel: f32,
    pub grounded: bool,
    /// Height of the surface point the character last stood on, or of the point it was placed on.
    /// No autostep lifts it onto a point more than the step limit above
    /// [`CharacterMotion::step_reference`], which never trusts it above the soles' reach.
    pub height: f32,
    /// How far the capsule floated above resting on the ground at the last step: the controller
    /// keeps a gap below the capsule that varies from step to step by up to its offset. Zero while
    /// airborne or on a dynamic support.
    pub float_above_rest: f32,
    /// Ticks since ground contact was last seen: 0 while grounded, saturates.
    pub ticks_airborne: u32,
}

impl Footing {
    /// A character that has not touched the ground yet.
    pub(super) const fn airborne() -> Self {
        Self {
            vertical_vel: 0.0,
            grounded: false,
            height: 0.0,
            float_above_rest: 0.0,
            ticks_airborne: u32::MAX,
        }
    }

    /// Integrates gravity over `dt` while airborne: full gravity while rising,
    /// [`GRAVITY_FALL`] from the apex on, so a walk off a ledge (v = 0) starts straight on the fall
    /// branch. Returns the vertical velocity the step started with; the capsule travels the mean
    /// of that and the new one, which is exact under constant gravity, so a jump peaks at its
    /// height whatever the step length.
    pub(super) fn fall(&mut self, dt: f32) -> f32 {
        let at_start = self.vertical_vel;
        if !self.grounded {
            let gravity = if self.vertical_vel > 0.0 {
                GRAVITY
            } else {
                GRAVITY_FALL
            };
            self.vertical_vel = (self.vertical_vel - gravity * dt).max(-MAX_FALL_SPEED);
        }
        at_start
    }

    /// Holds the character weightless for a step: no gravity integrates and no vertical speed is
    /// kept, so none is carried into a later step. Returns the vertical velocity the step starts
    /// with: none.
    pub(super) fn float(&mut self) -> f32 {
        self.vertical_vel = 0.0;
        self.vertical_vel
    }

    /// Closes a step after the capsule moved from where it was to `pos`: glues a character that
    /// walked off the ground back onto it, records what it rests on, and brings the vertical
    /// velocity in line with what the collision allowed. `was_grounded` is the state the step
    /// began in, `achieved_rise` how far the collide-and-slide lifted the capsule, and
    /// `dynamic_support_height` the contact height of a dynamic body it landed on.
    pub(super) fn settle(
        &mut self,
        motion: &CharacterMotion,
        physics: &PhysicsContext,
        pos: &mut Vec3,
        was_grounded: bool,
        achieved_rise: f32,
        dynamic_support_height: Option<f32>,
        dt: f32,
    ) {
        // Ground stick: a tick that starts grounded, isn't a jump launch, and ends airborne glues
        // the capsule onto the walkable surface below it, see `CharacterMotion::ground_stick_drop`.
        if was_grounded
            && !self.grounded
            && self.vertical_vel <= 0.0
            && let Some(drop) = motion.ground_stick_drop(physics, *pos)
        {
            pos.y -= drop;
            self.grounded = true;
        }

        self.float_above_rest = 0.0;
        if self.grounded {
            self.ticks_airborne = 0;
            if self.vertical_vel <= 0.0 {
                let resting = motion.resting_on(physics, *pos, dynamic_support_height, self.height);
                self.float_above_rest = resting.float_above_rest;
                self.height = resting.footing_height;
            }
        } else {
            self.ticks_airborne = self.ticks_airborne.saturating_add(1);
        }
        if self.grounded && self.vertical_vel < 0.0 {
            self.vertical_vel = 0.0;
        }
        // The controller only clips the *movement*; mirror vertical clipping back into the tracked
        // velocity or a ceiling bump leaves the capsule pinned while the upward velocity decays
        // under rise gravity ("hover until the rise runs out"). While rising, snap/autostep are
        // inactive, so any vertical shortfall means overhead contact: adopt the achieved velocity
        // — flat ceilings zero it (the fall starts next step), sloped ceilings keep the slide
        // component. Tolerance is well above float noise, far below a real head bump.
        if self.vertical_vel > 0.0 {
            let achieved = achieved_rise / dt;
            if achieved < self.vertical_vel - 0.5 {
                self.vertical_vel = achieved.max(0.0);
            }
        }
    }
}

/// A character's capsule with the limits it moves by, and the controller built from them.
pub(super) struct CharacterMotion {
    shape: CharacterShape,
    limits: MotionLimits,
    capsule: Capsule,
    /// The turn of the capsule about the vertical axis: identity until the body is turned.
    facing: Quat,
    controller: KinematicCharacterController,
    /// Whether the collide-and-slide counts the colliders of NPC bodies as walls. Every other
    /// query of the character, the ground under it included, never sees them.
    sees_npc_bodies: bool,
    /// Whether the scene of the character leaves out the colliders of ragdolls (the static ones a
    /// ragdoll-capable placement keeps until its bodies spawn, and its bodies). Off, the character
    /// meets them like any other static collider.
    omits_ragdoll_props: bool,
    /// The furniture the character occupies, if any.
    occupied_furniture: Option<OccupiedFurniture>,
}

/// Furniture a character occupies: it carries the character weightless, and no query of the
/// character meets its colliders.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct OccupiedFurniture {
    /// The packed reference bits of its colliders; `None` while none of them is loaded.
    pub(super) colliders: Option<u128>,
}

/// What one collide-and-slide made of a desired translation.
pub(super) struct Movement {
    pub effective: EffectiveCharacterMovement,
    /// The colliders of NPC bodies the movement ran into, each as often as the controller met it.
    pub npc_body_hits: Vec<ColliderHandle>,
    /// All colliders the movement ran into, each as often as the controller met it.
    pub touched: Vec<ColliderHandle>,
}

/// A point the capsule rests on.
pub(super) struct StaticFooting {
    pub(super) height: f32,
    /// How far the capsule moves down before it touches the point.
    pub(super) gap: f32,
    /// Whether the point touches the rounded bottom no steeper than the controller climbs, so the
    /// capsule stands on it rather than grazing it at the side.
    pub(super) walkable: bool,
    /// The collider the point belongs to.
    pub(super) collider: ColliderHandle,
}

impl CharacterMotion {
    pub(super) fn new(shape: CharacterShape, limits: MotionLimits) -> Self {
        Self {
            sees_npc_bodies: false,
            omits_ragdoll_props: false,
            occupied_furniture: None,
            shape,
            limits,
            capsule: Capsule::new(shape.segment[0], shape.segment[1], shape.radius),
            facing: Quat::IDENTITY,
            controller: KinematicCharacterController {
                up: Vec3::Y,
                offset: CharacterLength::Absolute(limits.offset),
                slide: true,
                autostep: Some(CharacterAutostep {
                    max_height: CharacterLength::Absolute(limits.step_up),
                    min_width: CharacterLength::Absolute(limits.step_min_width),
                    include_dynamic_bodies: false,
                }),
                max_slope_climb_angle: limits.max_slope_climb,
                min_slope_slide_angle: limits.min_slope_slide,
                snap_to_ground: Some(CharacterLength::Absolute(limits.snap_len)),
                normal_nudge_factor: NORMAL_NUDGE_FACTOR,
            },
        }
    }

    /// The same character, now stopped and slid along by the colliders of NPC bodies.
    pub(super) fn seeing_npc_bodies(mut self) -> Self {
        self.sees_npc_bodies = true;
        self
    }

    /// The same character, whose scene no longer includes the colliders of ragdolls.
    pub(super) fn omitting_ragdoll_props(mut self) -> Self {
        self.omits_ragdoll_props = true;
        self
    }

    /// The furniture the character occupies, or `None`.
    pub(super) fn occupy_furniture(&mut self, furniture: Option<OccupiedFurniture>) {
        self.occupied_furniture = furniture;
    }

    /// Whether the character occupies furniture.
    pub(super) fn occupies_furniture(&self) -> bool {
        self.occupied_furniture.is_some()
    }

    /// The furniture the character occupies, if any.
    pub(super) fn occupied_furniture(&self) -> Option<OccupiedFurniture> {
        self.occupied_furniture
    }

    fn exempt_colliders(&self) -> Option<u128> {
        self.occupied_furniture
            .and_then(|furniture| furniture.colliders)
    }

    /// The scene of this character that the library carries, with `sees_npc_bodies` for the
    /// colliders of NPC bodies, without the occupied furniture.
    fn library_scene<'a>(
        &self,
        physics: &'a PhysicsContext,
        sees_npc_bodies: bool,
    ) -> MoverScene<'a> {
        MoverScene::library(physics, sees_npc_bodies)
            .omitting_ragdoll_props(self.omits_ragdoll_props)
            .exempting(self.exempt_colliders())
    }

    pub(super) fn capsule(&self) -> &Capsule {
        &self.capsule
    }

    pub(super) fn limits(&self) -> &MotionLimits {
        &self.limits
    }

    /// Turns the capsule about the vertical axis to `yaw`: radians, 0 facing engine -Z. Only a
    /// capsule that is not centred on the body position changes by it.
    pub(super) fn face(&mut self, yaw: f32) {
        self.facing = Quat::from_rotation_y(yaw);
    }

    /// How far from a wall the body position can stop: the horizontal reach of the capsule and
    /// the controller gap.
    pub(super) fn footprint(&self) -> f32 {
        self.shape.horizontal_reach() + self.limits.offset
    }

    /// Height of the body position above the soles: the soles are the lowest point of the capsule
    /// less the controller gap.
    pub(super) fn origin_above_feet(&self) -> f32 {
        self.shape.reach_below + self.limits.offset
    }

    /// The soles of the capsule whose body position is `center`.
    pub(super) fn soles_below(&self, center: Vec3) -> Vec3 {
        center - Vec3::Y * self.origin_above_feet()
    }

    /// The pose of the capsule when the body position is `center`.
    pub(super) fn pose(&self, center: Vec3) -> Pose {
        Pose::from_parts(center, self.facing)
    }

    /// Height the autostep limit is measured from: the point the character last stood on, but no
    /// higher than a footing can lie above the soles: on the steepest walkable slope while
    /// grounded, at the soles while airborne. A fall, a spawn over the void or a support that
    /// vanished underfoot so cannot leave it above the character, and a grounded tick on nothing
    /// walkable has already lowered it to the soles.
    pub(super) fn step_reference(&self, grounded: bool, footing_height: f32, soles: f32) -> f32 {
        let highest_footing = if grounded {
            soles
                + self.limits.offset
                + self.shape.radius * (1.0 - self.limits.max_slope_climb.cos())
        } else {
            soles
        };
        footing_height.min(highest_footing)
    }

    /// The collide-and-slide, with every autostep held to the step limit above the step
    /// reference of a character that last stood at `footing_height`. The controller lifts the
    /// soles, which sag below that point on a slope, so it may lift them by that sag more. Its
    /// own step limit also grows with the approach angle, so a move that rose more than
    /// `desired` asked for is redone without autostep when the point it would stand on is
    /// higher, or when it would stand on nothing.
    pub(super) fn move_within_step_limit(
        &self,
        physics: &PhysicsContext,
        start: Vec3,
        desired: Vec3,
        dt: f32,
        grounded: bool,
        footing_height: f32,
    ) -> Movement {
        let scene = self.library_scene(physics, self.sees_npc_bodies);
        self.move_within_step_limit_on(&scene, start, desired, dt, grounded, footing_height)
    }

    /// The colliders the capsule at `center` overlaps while the character occupies furniture, and
    /// none otherwise: what [`Self::scene_exempting`] leaves out of its scene for the step.
    pub(super) fn colliders_overlapped_while_occupying(
        &self,
        physics: &PhysicsContext,
        support: Option<RigidBodyHandle>,
        no_bodies: &RigidBodySet,
        center: Vec3,
    ) -> Vec<ColliderHandle> {
        if !self.occupies_furniture() {
            return Vec::new();
        }
        self.scene(physics, support, no_bodies)
            .overlapping(&self.capsule, self.pose(center))
    }

    /// [`Self::scene`] without the colliders `overlapped`: the scene of the character's own step
    /// while it occupies furniture. Every other mover keeps [`Self::scene`], so what a clip move,
    /// a carry or the ground stick meets does not change.
    pub(super) fn scene_exempting<'a>(
        &self,
        physics: &'a PhysicsContext,
        support: Option<RigidBodyHandle>,
        no_bodies: &'a RigidBodySet,
        overlapped: &'a [ColliderHandle],
    ) -> MoverScene<'a> {
        self.scene(physics, support, no_bodies)
            .exempting_overlapped(overlapped)
    }

    /// The scene of a character that stands on `support`, if it does: the library carries one
    /// that stands on nothing kinematic, and nothing but the caller's lift carries the other.
    /// `no_bodies` is an empty body set the caller holds on its stack.
    pub(super) fn scene<'a>(
        &self,
        physics: &'a PhysicsContext,
        support: Option<RigidBodyHandle>,
        no_bodies: &'a RigidBodySet,
    ) -> MoverScene<'a> {
        match support {
            Some(support) => MoverScene::carried(physics, self.sees_npc_bodies, no_bodies, support)
                .omitting_ragdoll_props(self.omits_ragdoll_props)
                .exempting(self.exempt_colliders()),
            None => self.library_scene(physics, self.sees_npc_bodies),
        }
    }

    /// [`Self::move_within_step_limit`] through `scene`.
    pub(super) fn move_within_step_limit_on(
        &self,
        scene: &MoverScene,
        start: Vec3,
        desired: Vec3,
        dt: f32,
        grounded: bool,
        footing_height: f32,
    ) -> Movement {
        let soles = self.soles_below(start).y;
        let reference = self.step_reference(grounded, footing_height, soles);
        let soles_sag = (reference - soles).max(0.0);
        let controller = KinematicCharacterController {
            autostep: self.controller.autostep.map(|autostep| CharacterAutostep {
                max_height: CharacterLength::Absolute(self.limits.step_up + soles_sag),
                ..autostep
            }),
            snap_to_ground: if self.occupies_furniture() {
                None
            } else {
                self.controller.snap_to_ground
            },
            ..self.controller
        };
        let movement = self.move_capsule(&controller, scene, start, desired, dt);
        if movement.effective.translation.y <= desired.y {
            return movement;
        }
        let end = start + movement.effective.translation;
        let within_limit = self
            .static_footing(scene.physics(), end, self.soles_below(end).y)
            .is_some_and(|footing| footing.height - reference <= self.limits.step_up);
        if within_limit {
            return movement;
        }
        let without_autostep = KinematicCharacterController {
            autostep: None,
            ..self.controller
        };
        self.move_capsule(&without_autostep, scene, start, desired, dt)
    }

    /// The collide-and-slide of `delta` through `scene` without autostep and without the glue
    /// back onto the ground: how far the capsule goes before something stops it.
    pub(super) fn sweep(&self, scene: &MoverScene, start: Vec3, delta: Vec3, dt: f32) -> Movement {
        let free = KinematicCharacterController {
            autostep: None,
            snap_to_ground: None,
            ..self.controller
        };
        self.move_capsule(&free, scene, start, delta, dt)
    }

    #[cfg(test)]
    pub(super) fn clip_step_is_free(&self, scene: &MoverScene, start: Vec3, end: Vec3) -> bool {
        let delta = end - start;
        let length = delta.length();
        length <= super::mover_scene::ZERO_DESIRED
            || scene.queries(|queries| {
                queries
                    .cast_shape(
                        &self.pose(start),
                        delta / length,
                        &self.capsule,
                        ShapeCastOptions {
                            target_distance: self.limits.offset,
                            stop_at_penetration: false,
                            max_time_of_impact: length,
                            compute_impact_geometry_on_penetration: true,
                        },
                    )
                    .is_none()
            })
    }

    #[cfg(test)]
    pub(super) fn clip_floor_height(scene: &MoverScene, center: Vec3) -> Option<f32> {
        let ray = Ray::new(center, Vec3::NEG_Y);
        let (_, distance) = scene.queries(|queries| queries.cast_ray(&ray, f32::MAX, false))?;
        Some(center.y - distance)
    }

    /// One collide-and-slide of the capsule from `start` through `scene`. Every move of a
    /// character goes through here.
    fn move_capsule(
        &self,
        controller: &KinematicCharacterController,
        scene: &MoverScene,
        start: Vec3,
        desired: Vec3,
        dt: f32,
    ) -> Movement {
        let mut npc_body_hits = Vec::new();
        let mut touched = Vec::new();
        let effective = scene.queries(|queries| {
            controller.move_shape(
                dt,
                queries,
                &self.capsule,
                &self.pose(start),
                desired,
                |collision| {
                    touched.push(collision.handle);
                    if scene.physics().is_npc_body_collider(collision.handle) {
                        npc_body_hits.push(collision.handle);
                    }
                },
            )
        });
        Movement {
            effective,
            npc_body_hits,
            touched,
        }
    }

    /// How far down a capsule centred at `center` that walked off the ground is glued back onto
    /// a walkable surface (Source-engine "`StayOnGround`" analog), or `None` where there is none
    /// within reach. Rapier's built-in `snap_to_ground` is double-gated: it needs ground contact
    /// within offset+0.05 at the START pose, and a downward component in the APPLIED translation.
    /// A grounded capsule moving horizontally out over a downslope satisfies neither —
    /// translation.y is exactly 0, nothing blocks the move — so it goes airborne and falls from
    /// v = 0, taking dozens of ticks to recontact a steep slope: the downhill bounce. The normal
    /// check keeps cliff faces from grabbing the capsule at ledge lips. Taller drops — real
    /// ledges — still fall naturally.
    pub(super) fn ground_stick_drop(&self, physics: &PhysicsContext, center: Vec3) -> Option<f32> {
        let (_, hit) = self.library_scene(physics, false).queries(|queries| {
            queries.cast_shape(
                &self.pose(center),
                -Vec3::Y,
                &self.capsule,
                ShapeCastOptions {
                    target_distance: self.limits.offset,
                    stop_at_penetration: false,
                    max_time_of_impact: self.limits.ground_stick_reach,
                    compute_impact_geometry_on_penetration: true,
                },
            )
        })?;
        (hit.normal1.y >= self.limits.max_slope_climb.cos()).then_some(hit.time_of_impact)
    }

    /// What a grounded character centred at `center` rests on: the contact height of a dynamic
    /// support when it stands on one, else the static footing it can walk on, else the lower of
    /// its soles and the `previous_footing_height`.
    pub(super) fn resting_on(
        &self,
        physics: &PhysicsContext,
        center: Vec3,
        dynamic_support_height: Option<f32>,
        previous_footing_height: f32,
    ) -> Resting {
        let soles = self.soles_below(center).y;
        let footing = dynamic_support_height
            .is_none()
            .then(|| self.static_footing(physics, center, soles))
            .flatten()
            .filter(|footing| footing.walkable);
        Resting {
            float_above_rest: footing
                .as_ref()
                .map_or(0.0, |footing| self.float_above_rest(footing)),
            footing_height: dynamic_support_height
                .or_else(|| footing.map(|footing| footing.height))
                .unwrap_or(previous_footing_height.min(soles)),
        }
    }

    /// The static point the capsule centred at `center` with its soles at `soles` rests on: the first
    /// one below it, when that touches the rounded bottom below its rim and lies within the
    /// controller gap of the soles. The rounded bottom rests on an edge itself while the
    /// controller's autostep has only partly lifted it onto a step, so this is the top of whatever it
    /// climbed; a capsule held up only at its side rests on nothing.
    pub(super) fn static_footing(
        &self,
        physics: &PhysicsContext,
        center: Vec3,
        soles: f32,
    ) -> Option<StaticFooting> {
        self.library_scene(physics, false)
            .queries(|queries| self.footing_in(queries, center, soles, 2.0 * self.limits.offset))
    }

    /// The point of the body `body` the capsule centred at `center` rests on, when the capsule
    /// floats no more than the snap length above it: how far a character that stands on a body
    /// stays on it. The other colliders of the scene are not looked at.
    pub(super) fn footing_on_body(
        &self,
        physics: &PhysicsContext,
        center: Vec3,
        soles: f32,
        body: RigidBodyHandle,
    ) -> Option<StaticFooting> {
        let is_on_body = |_: ColliderHandle, collider: &Collider| {
            collider.parent() == Some(body)
                && self
                    .exempt_colliders()
                    .is_none_or(|bits| collider.user_data & REF_BITS != bits)
        };
        let mut filter = mover_scene_query_filter(false, self.omits_ragdoll_props);
        filter.predicate = Some(&is_on_body);
        let queries = physics.world.query_pipeline_with_filter(filter);
        self.footing_in(&queries, center, soles, self.limits.snap_len)
    }

    /// [`Self::static_footing`] over `queries`, for a capsule that floats up to `reach` above the
    /// point.
    fn footing_in(
        &self,
        queries: &QueryPipeline,
        center: Vec3,
        soles: f32,
        reach: f32,
    ) -> Option<StaticFooting> {
        let offset = self.limits.offset;
        // A point touching the rounded bottom below its rim more than this far down lies below the
        // soles less the gap.
        let deepest_footing = (self.capsule.radius + offset).max(reach);
        let (collider, hit) = queries.cast_shape(
            &self.pose(center),
            -Vec3::Y,
            &self.capsule,
            ShapeCastOptions {
                target_distance: 0.0,
                stop_at_penetration: false,
                max_time_of_impact: deepest_footing,
                compute_impact_geometry_on_penetration: true,
            },
        )?;
        // Turning the capsule about the vertical axis leaves the height of the witness as it is.
        let contact_above_center = hit.witness2.y;
        let below_the_rim = self.shape.lower_end().y - contact_above_center;
        let height = center.y - hit.time_of_impact + contact_above_center;
        let lowest_footing = soles - offset - (reach - 2.0 * offset);
        (below_the_rim > offset && height >= lowest_footing).then_some(StaticFooting {
            height,
            gap: hit.time_of_impact,
            walkable: below_the_rim >= self.capsule.radius * self.limits.max_slope_climb.cos(),
            collider,
        })
    }

    /// How far the capsule floats above resting on `footing` at the controller's offset. Held
    /// within the offset either way, so it only ever takes out the controller's own variation and
    /// never hides a step or a drop.
    fn float_above_rest(&self, footing: &StaticFooting) -> f32 {
        let offset = self.limits.offset;
        (footing.gap - offset).clamp(-offset, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::FIXED_DT;
    use crate::sim::collision::{ColShape, PartShape};
    use crate::sim::mirror::NPC_BODY_GROUP;
    use crate::sim::physics::test_support::{
        GROUND_CELL, bake, ground_batch, object_group, placement,
    };
    use crate::sim::test_world::prop_box;
    use glam::{Quat, Vec2};

    const STEP_UP: f32 = 2.0;
    const BLOCK_PATH: &str = "meshes\\block.glb";
    /// Where the blocks' near face is along x.
    const FACE_X: f32 = 200.0;
    const Z: f32 = -100.0;
    /// Off the terrain quad seams: a capsule of radius 2.5 that starts on one at 180 snags there.
    const START_SHORT_OF_FACE: f32 = 17.3;

    fn limits() -> MotionLimits {
        MotionLimits {
            offset: 0.05,
            step_up: STEP_UP,
            step_min_width: 1.0,
            max_slope_climb: 60.0_f32.to_radians(),
            min_slope_slide: 75.0_f32.to_radians(),
            snap_len: 1.5,
            ground_stick_reach: 2.5,
        }
    }

    fn motion(radius: f32, height: f32) -> CharacterMotion {
        CharacterMotion::new(CharacterShape::upright(height, radius), limits())
    }

    const LYING_RADIUS: f32 = 2.5;
    const LYING_HALF_SEGMENT: f32 = 6.0;

    /// A capsule lying along the actor's z axis, like a quadruped's, turned to face `yaw`.
    fn lying_motion(yaw: f32) -> CharacterMotion {
        let half = Vec3::Z * LYING_HALF_SEGMENT;
        let mut motion = CharacterMotion::new(
            CharacterShape::oriented(-half, half, LYING_RADIUS),
            limits(),
        );
        motion.face(yaw);
        motion
    }

    /// Flat ground at height 0 and a block `top` high whose near face is at `FACE_X`.
    fn world_with_block(top: f32) -> PhysicsContext {
        let block: PartShape = prop_box(
            BLOCK_PATH,
            Vec3::new(FACE_X + 20.0, top / 2.0, Z),
            Vec3::new(20.0, top / 2.0, 50.0),
        )
        .shape;
        world_with_part(block, Vec3::new(FACE_X + 20.0, top / 2.0, Z))
    }

    /// Flat ground at height 0 and a ramp of `slope` radians rising from `FACE_X`.
    fn world_with_ramp(slope: f32) -> PhysicsContext {
        let along = Vec2::new(slope.cos(), slope.sin());
        let normal = Vec2::new(-slope.sin(), slope.cos());
        let half_length = 100.0;
        let half_thickness = 1.0;
        let center = Vec2::new(FACE_X, 0.0) + along * (half_length - 5.0) - normal * half_thickness;
        let mut ramp = prop_box(BLOCK_PATH, Vec3::new(center.x, center.y, Z), Vec3::ZERO).shape;
        ramp.shape = ColShape::Box {
            center: Vec3::ZERO,
            rotation: Quat::from_rotation_z(slope),
            half_extents: Vec3::new(half_length, half_thickness, 50.0),
        };
        world_with_part(ramp, Vec3::new(center.x, center.y, Z))
    }

    fn world_with_part(shape: PartShape, at: Vec3) -> PhysicsContext {
        let mut batch = ground_batch();
        batch.objects.push(object_group(
            BLOCK_PATH,
            vec![placement("0A0000:Fallout4.esm", at)],
            false,
            None,
        ));
        let baked = bake(&batch, &[(BLOCK_PATH, vec![shape])]);
        let mut physics = PhysicsContext::new();
        physics.add_cell(GROUND_CELL, &batch, Some(&baked));
        physics.step();
        physics
    }

    /// Where a character that starts on the ground `START_SHORT_OF_FACE` short of the face ends after
    /// walking at the face for a second at 30 units per second.
    fn walk_at_the_face(motion: &CharacterMotion, physics: &PhysicsContext) -> Vec3 {
        let lift = motion.origin_above_feet();
        let mut pos = Vec3::new(FACE_X - START_SHORT_OF_FACE, lift, Z);
        let mut footing_height = 0.0;
        let mut grounded = true;
        for _ in 0..60 {
            let desired = Vec3::new(30.0 * FIXED_DT, -0.1, 0.0);
            let movement = motion.move_within_step_limit(
                physics,
                pos,
                desired,
                FIXED_DT,
                grounded,
                footing_height,
            );
            pos += movement.effective.translation;
            grounded = movement.effective.grounded;
            if grounded {
                footing_height = motion
                    .resting_on(physics, pos, None, footing_height)
                    .footing_height;
            }
        }
        pos
    }

    /// Flat ground and, standing on it with its near face at `FACE_X`, a body collider as an NPC's
    /// would be: `top` high, in the group of NPC bodies.
    fn world_with_npc_body(top: f32) -> PhysicsContext {
        let mut physics = PhysicsContext::new();
        physics.add_cell(GROUND_CELL, &ground_batch(), None);
        physics.world.insert_collider(
            ColliderBuilder::cuboid(20.0, top / 2.0, 50.0)
                .translation(Vec3::new(FACE_X + 20.0, top / 2.0, Z))
                .collision_groups(InteractionGroups::new(
                    NPC_BODY_GROUP,
                    Group::ALL,
                    InteractionTestMode::And,
                )),
            None,
        );
        physics.step();
        physics
    }

    #[test]
    fn only_a_character_that_sees_npc_bodies_is_stopped_by_one() {
        let body = world_with_npc_body(100.0);
        let sees = motion(2.5, 12.6).seeing_npc_bodies();
        let ignores = motion(2.5, 12.6);

        let stopped = walk_at_the_face(&sees, &body);
        let passed = walk_at_the_face(&ignores, &body);

        assert!((stopped.x - (FACE_X - 2.5)).abs() < 0.2, "{stopped}");
        assert!(passed.x > FACE_X, "{passed}");
    }

    #[test]
    fn what_a_character_rests_on_is_never_the_collider_of_an_npc_body() {
        let body = world_with_npc_body(1.0);
        let sees = motion(2.5, 12.6).seeing_npc_bodies();
        let on_top = Vec3::new(FACE_X + 10.0, 1.0 + sees.origin_above_feet(), Z);

        let resting = sees.resting_on(&body, on_top, None, 0.0);

        assert_eq!(resting.footing_height, 0.0);
        assert!(
            sees.ground_stick_drop(&body, on_top)
                .is_some_and(|drop| drop > 0.5)
        );
    }

    #[test]
    fn a_wall_stops_each_capsule_by_its_own_radius() {
        let wall = world_with_block(100.0);
        for radius in [1.0, 2.5, 4.0] {
            let end = walk_at_the_face(&motion(radius, 5.0 * radius), &wall);
            assert!(
                (end.x - (FACE_X - radius)).abs() < 0.2,
                "radius {radius} ended at x = {}",
                end.x
            );
        }
    }

    #[test]
    fn a_character_climbs_what_its_step_limit_allows_and_is_stopped_by_what_it_does_not() {
        let low = world_with_block(STEP_UP - 0.5);
        let high = world_with_block(STEP_UP + 1.0);
        for (radius, height) in [(1.0, 6.0), (2.5, 12.6)] {
            let motion = motion(radius, height);
            let lift = center_above_feet(height, limits().offset);
            let climbed = walk_at_the_face(&motion, &low);
            assert!(
                climbed.x > FACE_X + radius && (climbed.y - (STEP_UP - 0.5 + lift)).abs() < 0.1,
                "radius {radius} did not climb: {climbed}"
            );
            let blocked = walk_at_the_face(&motion, &high);
            assert!(
                blocked.x < FACE_X && (blocked.y - lift).abs() < 0.1,
                "radius {radius} was not stopped: {blocked}"
            );
        }
    }

    #[test]
    fn an_upright_capsule_rests_with_its_centre_half_its_height_and_the_gap_above_the_soles() {
        assert_eq!(
            motion(2.5, 12.6).origin_above_feet(),
            center_above_feet(12.6, limits().offset)
        );
    }

    #[test]
    fn the_footprint_is_the_horizontal_reach_of_the_capsule_and_the_gap() {
        let offset = limits().offset;
        assert_eq!(motion(2.5, 12.6).footprint(), 2.5 + offset);
        let lying = lying_motion(0.7);
        assert_eq!(
            lying.footprint(),
            LYING_HALF_SEGMENT + LYING_RADIUS + offset
        );
        let shifted = CharacterShape::oriented(
            Vec3::new(3.0, 5.0, -4.0),
            Vec3::new(1.0, 5.0, 0.5),
            LYING_RADIUS,
        );
        assert_eq!(shifted.horizontal_reach(), 5.0 + LYING_RADIUS);
    }

    #[test]
    fn a_capsule_rests_on_its_lowest_point_wherever_the_body_position_lies_to_it() {
        let radius = LYING_RADIUS;
        let at_origin = lying_motion(0.0);
        assert_eq!(
            at_origin.origin_above_feet(),
            radius + limits().offset,
            "a lying capsule rests on its radius"
        );
        let raised = Vec3::Y * 10.0;
        let shape = CharacterShape::oriented(
            raised - Vec3::Z * LYING_HALF_SEGMENT,
            raised + Vec3::Z * LYING_HALF_SEGMENT,
            radius,
        );
        let floating = CharacterMotion::new(shape, limits());
        assert_eq!(
            floating.origin_above_feet(),
            radius - raised.y + limits().offset,
            "a segment held above the body position still rests on the ground"
        );
    }

    #[test]
    fn a_lying_capsule_stands_on_the_ground_it_is_over() {
        let physics = world_with_block(1.0);
        let motion = lying_motion(0.0);
        let floating = Vec3::new(FACE_X - 50.0, 0.03 + motion.origin_above_feet(), Z);
        let resting = motion.resting_on(&physics, floating, None, 9.0);
        assert!(resting.footing_height.abs() < 0.01, "{resting:?}");
        assert!(
            (resting.float_above_rest - 0.03).abs() < 0.01,
            "{resting:?}"
        );
        assert!(motion.ground_stick_drop(&physics, floating).is_some());
    }

    #[test]
    fn a_lying_capsule_is_stopped_by_a_wall_by_the_half_of_its_length_it_faces_the_wall_with() {
        let wall = world_with_block(100.0);
        let sideways = walk_at_the_face(&lying_motion(0.0), &wall);
        assert!(
            (sideways.x - (FACE_X - LYING_RADIUS)).abs() < 0.2,
            "along the wall it ended at x = {}",
            sideways.x
        );
        let head_on = walk_at_the_face(&lying_motion(std::f32::consts::FRAC_PI_2), &wall);
        assert!(
            (head_on.x - (FACE_X - LYING_RADIUS - LYING_HALF_SEGMENT)).abs() < 0.2,
            "head on it ended at x = {}",
            head_on.x
        );
    }

    #[test]
    fn a_lying_capsule_climbs_what_its_step_limit_allows_and_is_stopped_by_what_it_does_not() {
        let motion = lying_motion(std::f32::consts::FRAC_PI_2);
        let lift = motion.origin_above_feet();
        let climbed = walk_at_the_face(&motion, &world_with_block(STEP_UP - 0.5));
        assert!(
            climbed.x > FACE_X && (climbed.y - (STEP_UP - 0.5 + lift)).abs() < 0.1,
            "it did not climb: {climbed}"
        );
        let blocked = walk_at_the_face(&motion, &world_with_block(STEP_UP + 1.0));
        assert!(
            blocked.x < FACE_X && (blocked.y - lift).abs() < 0.1,
            "it was not stopped: {blocked}"
        );
    }

    /// Capsules with a centre off the body position and an axis off the horizontal, one of them
    /// the Eyebot's bumper (12 degrees off z), whose placement the yaw sign and the lowest point
    /// can each be told from.
    fn off_centre_shapes() -> [CharacterShape; 2] {
        let tilt = 12.0_f32.to_radians();
        let axis = Vec3::new(0.0, tilt.sin(), tilt.cos());
        let eyebot_half = axis * 0.534;
        let eyebot_centre = Vec3::new(0.0, -0.342, -1.062);
        [
            CharacterShape::oriented(
                eyebot_centre - eyebot_half,
                eyebot_centre + eyebot_half,
                3.004,
            ),
            CharacterShape::oriented(Vec3::new(0.0, 2.0, -3.0), Vec3::new(0.0, 3.5, 11.0), 2.5),
        ]
    }

    const YAW_SWEEP: [f32; 8] = [0.0, 0.6, 1.5, 2.4, 3.2, 4.0, 5.0, -1.1];

    #[test]
    fn a_wall_stops_an_off_centre_capsule_by_its_reach_towards_the_wall_at_every_yaw() {
        let wall = world_with_block(100.0);
        for shape in off_centre_shapes() {
            for yaw in YAW_SWEEP {
                let mut motion = CharacterMotion::new(shape, limits());
                motion.face(yaw);
                let reach_to_the_wall = shape
                    .segment()
                    .iter()
                    .map(|end| end.x * yaw.cos() + end.z * yaw.sin())
                    .fold(f32::MIN, f32::max)
                    + shape.radius();
                let end = walk_at_the_face(&motion, &wall);
                assert!(
                    (end.x - (FACE_X - reach_to_the_wall)).abs() < 0.3,
                    "{shape:?} at yaw {yaw} ended at x = {}, expected {}",
                    end.x,
                    FACE_X - reach_to_the_wall
                );
            }
        }
    }

    #[test]
    fn an_off_centre_capsule_stands_on_the_ground_it_is_over_at_every_yaw() {
        let physics = world_with_block(1.0);
        for shape in off_centre_shapes() {
            for yaw in YAW_SWEEP {
                let mut motion = CharacterMotion::new(shape, limits());
                motion.face(yaw);
                let floating = Vec3::new(FACE_X - 50.0, 0.03 + motion.origin_above_feet(), Z);
                let resting = motion.resting_on(&physics, floating, None, 9.0);
                assert!(
                    resting.footing_height.abs() < 0.01
                        && (resting.float_above_rest - 0.03).abs() < 0.01,
                    "{shape:?} at yaw {yaw}: {resting:?}"
                );
            }
        }
    }

    /// A little above its rest on the ground, within the window the controller snaps from.
    const FLOATING_ABOVE_REST: f32 = 0.04;

    fn floating_above_the_ground() -> Vec3 {
        let rest = center_above_feet(12.6, limits().offset);
        Vec3::new(FACE_X - 50.0, rest + FLOATING_ABOVE_REST, Z)
    }

    #[test]
    fn a_standing_character_that_floats_a_little_above_the_ground_is_snapped_onto_it() {
        let physics = world_with_block(1.0);
        let movement = motion(2.5, 12.6).move_within_step_limit(
            &physics,
            floating_above_the_ground(),
            Vec3::ZERO,
            FIXED_DT,
            true,
            0.0,
        );

        assert!(
            (movement.effective.translation.y + FLOATING_ABOVE_REST).abs() < 0.01,
            "{}",
            movement.effective.translation
        );
    }

    #[test]
    fn a_character_that_occupies_furniture_is_not_snapped_onto_the_ground() {
        let physics = world_with_block(1.0);
        let mut seated = motion(2.5, 12.6);
        seated.occupy_furniture(Some(OccupiedFurniture { colliders: None }));

        let movement = seated.move_within_step_limit(
            &physics,
            floating_above_the_ground(),
            Vec3::ZERO,
            FIXED_DT,
            true,
            0.0,
        );

        assert_eq!(movement.effective.translation, Vec3::ZERO);
    }

    /// The nudge of the controller's defaults, the value the character's controller is meant to
    /// keep.
    const CONTROLLER_DEFAULT_NUDGE: f32 = 1.0e-4;
    const NUDGE_TOLERANCE: f32 = 1.0e-5;

    #[test]
    fn a_character_pressed_into_the_ground_is_lifted_by_the_controllers_nudge_and_by_nothing_else()
    {
        let physics = world_with_block(1.0);
        let press = |nudge: Option<f32>| {
            let mut seated = motion(2.5, 12.6);
            seated.occupy_furniture(Some(OccupiedFurniture { colliders: None }));
            if let Some(nudge) = nudge {
                seated.controller.normal_nudge_factor = nudge;
            }
            let rest = Vec3::new(FACE_X - 50.0, center_above_feet(12.6, limits().offset), Z);
            let into_the_ground = Vec3::new(0.0, -0.5, 0.0);
            seated
                .move_within_step_limit(&physics, rest, into_the_ground, FIXED_DT, true, 0.0)
                .effective
                .translation
                .y
        };

        let lift = press(None) - press(Some(0.0));

        assert!(
            (lift - CONTROLLER_DEFAULT_NUDGE).abs() < NUDGE_TOLERANCE,
            "the nudge lifted the body by {lift}"
        );
    }

    #[test]
    fn the_soles_below_a_tilted_capsule_are_the_ground_it_rests_on() {
        let physics = world_with_block(1.0);
        for shape in off_centre_shapes() {
            let motion = CharacterMotion::new(shape, limits());
            let mut pos = Vec3::new(FACE_X - 50.0, 6.0, Z);
            for _ in 0..120 {
                let movement = motion.move_within_step_limit(
                    &physics,
                    pos,
                    Vec3::new(0.0, -0.5, 0.0),
                    FIXED_DT,
                    false,
                    0.0,
                );
                pos += movement.effective.translation;
            }
            assert!(
                motion.soles_below(pos).y.abs() < 0.2,
                "{shape:?} came to rest with its soles at {}",
                motion.soles_below(pos).y
            );
        }
    }

    #[test]
    fn the_ground_glues_a_capsule_within_the_stick_reach_and_lets_it_fall_beyond() {
        let physics = world_with_block(1.0);
        let motion = motion(1.0, 6.0);
        let lift = center_above_feet(6.0, limits().offset);
        let above = |soles: f32| Vec3::new(FACE_X - 50.0, soles + lift, Z);
        let drop = motion
            .ground_stick_drop(&physics, above(1.5))
            .expect("ground within reach");
        assert!((drop - 1.5).abs() < 0.01, "drop = {drop}");
        assert_eq!(motion.ground_stick_drop(&physics, above(3.0)), None);
    }

    #[test]
    fn a_character_climbs_a_slope_up_to_its_climb_limit_and_is_stopped_by_a_steeper_one() {
        let motion = motion(2.5, 12.6);
        let lift = center_above_feet(12.6, limits().offset);
        let climbed = walk_at_the_face(&motion, &world_with_ramp(50.0_f32.to_radians()));
        assert!(
            climbed.y > lift + 3.0,
            "the gentle slope was not climbed: {climbed}"
        );
        let stopped = walk_at_the_face(&motion, &world_with_ramp(68.0_f32.to_radians()));
        assert!(
            stopped.y < lift + 0.1,
            "the steep slope was climbed: {stopped}"
        );
    }

    #[test]
    fn the_ground_stick_takes_a_slope_within_the_climb_limit_and_refuses_a_steeper_one() {
        let motion = motion(1.0, 6.0);
        let lift = center_above_feet(6.0, limits().offset);
        let above = |slope: f32| {
            let along = 20.0;
            let surface = along * slope.tan();
            Vec3::new(FACE_X + along, surface + 1.0 + lift, Z)
        };
        let gentle = 50.0_f32.to_radians();
        let steep = 68.0_f32.to_radians();
        assert!(
            motion
                .ground_stick_drop(&world_with_ramp(gentle), above(gentle))
                .is_some()
        );
        assert_eq!(
            motion.ground_stick_drop(&world_with_ramp(steep), above(steep)),
            None
        );
    }

    #[test]
    fn the_step_reference_is_the_last_footing_held_to_what_the_state_of_the_feet_allows() {
        let motion = motion(2.5, 12.6);
        let limits = limits();
        let sag = limits.offset + 2.5 * (1.0 - limits.max_slope_climb.cos());
        assert!((motion.step_reference(true, 100.0, 3.0) - (3.0 + sag)).abs() < 1.0e-5);
        assert_eq!(motion.step_reference(false, 100.0, 3.0), 3.0);
        assert_eq!(motion.step_reference(true, 1.0, 3.0), 1.0);
    }

    #[test]
    fn a_dynamic_support_is_what_the_character_rests_on_whatever_lies_below_it() {
        let physics = world_with_block(1.0);
        let motion = motion(1.0, 6.0);
        let lift = center_above_feet(6.0, limits().offset);
        let floating = Vec3::new(FACE_X - 50.0, 0.03 + lift, Z);

        let on_static = motion.resting_on(&physics, floating, None, 9.0);
        assert!(on_static.footing_height.abs() < 0.01, "{on_static:?}");
        assert!(
            (on_static.float_above_rest - 0.03).abs() < 0.01,
            "{on_static:?}"
        );

        let on_dynamic = motion.resting_on(&physics, floating, Some(5.0), 9.0);
        assert_eq!(
            on_dynamic,
            Resting {
                float_above_rest: 0.0,
                footing_height: 5.0
            }
        );
    }

    #[test]
    fn without_a_walkable_footing_the_character_rests_at_its_soles_or_its_lower_previous_footing() {
        let physics = world_with_block(1.0);
        let motion = motion(1.0, 6.0);
        let lift = center_above_feet(6.0, limits().offset);
        let airborne = Vec3::new(FACE_X - 50.0, 3.0 + lift, Z);
        for (previous, footing_height) in [(9.0, 3.0), (1.0, 1.0)] {
            let resting = motion.resting_on(&physics, airborne, None, previous);
            assert!(
                (resting.footing_height - footing_height).abs() < 1.0e-4,
                "{resting:?}"
            );
            assert_eq!(resting.float_above_rest, 0.0);
        }
    }

    fn airborne_footing(vertical_vel: f32) -> Footing {
        Footing {
            vertical_vel,
            ..Footing::airborne()
        }
    }

    /// Settles a footing that ended its step over open air, 20 units above the ground.
    fn settle_over_air(footing: &mut Footing, was_grounded: bool, achieved_rise: f32) -> Vec3 {
        let physics = world_with_block(1.0);
        let motion = motion(1.0, 6.0);
        let mut pos = Vec3::new(FACE_X - 50.0, 20.0, Z);
        footing.settle(
            &motion,
            &physics,
            &mut pos,
            was_grounded,
            achieved_rise,
            None,
            FIXED_DT,
        );
        pos
    }

    #[test]
    fn a_grounded_footing_does_not_fall_and_reports_the_velocity_it_started_with() {
        let mut footing = Footing {
            grounded: true,
            ..airborne_footing(-3.0)
        };
        assert_eq!(footing.fall(FIXED_DT), -3.0);
        assert_eq!(footing.vertical_vel, -3.0);
    }

    #[test]
    fn gravity_pulls_a_rising_footing_with_the_rise_gravity_and_a_resting_or_falling_one_with_the_fall_gravity()
     {
        let mut rising = airborne_footing(10.0);
        assert_eq!(rising.fall(FIXED_DT), 10.0);
        assert_eq!(rising.vertical_vel, 10.0 - GRAVITY * FIXED_DT);

        for start in [0.0, -10.0] {
            let mut falling = airborne_footing(start);
            assert_eq!(falling.fall(FIXED_DT), start);
            assert_eq!(falling.vertical_vel, start - GRAVITY_FALL * FIXED_DT);
        }
    }

    #[test]
    fn a_falling_footing_never_exceeds_the_terminal_speed() {
        let mut footing = airborne_footing(-MAX_FALL_SPEED);
        footing.fall(FIXED_DT);
        assert_eq!(footing.vertical_vel, -MAX_FALL_SPEED);
    }

    #[test]
    fn the_ticks_airborne_count_each_settled_step_without_ground_and_restart_on_ground_contact() {
        let mut footing = Footing {
            ticks_airborne: 0,
            ..airborne_footing(-1.0)
        };
        for expected in 1..=3 {
            settle_over_air(&mut footing, false, 0.0);
            assert_eq!(footing.ticks_airborne, expected);
        }
        footing.grounded = true;
        settle_over_air(&mut footing, true, 0.0);
        assert_eq!(footing.ticks_airborne, 0);

        let mut never_landed = airborne_footing(-1.0);
        settle_over_air(&mut never_landed, false, 0.0);
        assert_eq!(never_landed.ticks_airborne, u32::MAX);
    }

    #[test]
    fn a_settled_airborne_step_forgets_the_float_of_the_one_before() {
        let mut footing = Footing {
            float_above_rest: 0.04,
            ..airborne_footing(-1.0)
        };
        settle_over_air(&mut footing, false, 0.0);
        assert_eq!(footing.float_above_rest, 0.0);
    }

    #[test]
    fn the_ground_stick_glues_only_a_step_that_began_grounded_and_is_not_rising() {
        let lift = center_above_feet(6.0, limits().offset);
        let over_ground = |footing: &mut Footing, was_grounded: bool| {
            let physics = world_with_block(1.0);
            let motion = motion(1.0, 6.0);
            let mut pos = Vec3::new(FACE_X - 50.0, 1.5 + lift, Z);
            footing.settle(
                &motion,
                &physics,
                &mut pos,
                was_grounded,
                0.0,
                None,
                FIXED_DT,
            );
            pos
        };

        let mut glued = airborne_footing(-1.0);
        let pos = over_ground(&mut glued, true);
        assert!(glued.grounded && glued.vertical_vel == 0.0);
        assert!((pos.y - lift).abs() < 0.01, "{pos}");

        let mut launched = airborne_footing(5.0);
        over_ground(&mut launched, true);
        assert!(!launched.grounded);

        let mut was_in_the_air = airborne_footing(-1.0);
        over_ground(&mut was_in_the_air, false);
        assert!(!was_in_the_air.grounded);
    }

    #[test]
    fn a_ceiling_bump_adopts_the_rise_the_collision_allowed_and_a_free_rise_keeps_its_velocity() {
        let mut bumped = airborne_footing(10.0);
        settle_over_air(&mut bumped, false, 0.0);
        assert_eq!(bumped.vertical_vel, 0.0);

        let mut free = airborne_footing(10.0);
        settle_over_air(&mut free, false, 10.0 * FIXED_DT);
        assert_eq!(free.vertical_vel, 10.0);
    }
}
