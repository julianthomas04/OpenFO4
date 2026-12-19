//! A character that stands on a kinematic body (a lift, a sliding gangway) moves with it. The
//! body's own motion across the physics step that just ran is applied at the soles, swept through
//! the scene so that a ceiling or a wall stops it, before the character walks. That lift is the
//! one mechanism that carries the character: the library's own carry is off while it stands on
//! the body (see [`MoverScene`]).

use glam::Vec3;
use rapier3d::prelude::{ColliderHandle, RigidBodyHandle};

use super::character_motion::{CharacterMotion, StaticFooting};
use super::mover_scene::{MoverScene, ZERO_DESIRED};
use super::physics::PhysicsContext;

/// The kinematic body a character stands on. A handle names its body for as long as the body
/// lives: a removed body is not found again, whatever is inserted afterwards.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct KinematicSupport {
    pub(super) body: RigidBodyHandle,
}

/// What the support did to the soles at `soles` across the physics step that just ran: `None`
/// when no step ran since the last call, which carries nothing.
pub(super) fn support_carry(
    physics: &mut PhysicsContext,
    support: KinematicSupport,
    soles: Vec3,
) -> Option<Vec3> {
    physics
        .take_kinematic_motion(support.body)
        .map(|motion| motion.displacement_at(soles))
}

/// How a lift went.
pub(super) struct Lift {
    /// How far the character moved with the support.
    pub(super) carried: Vec3,
    /// A ceiling or a wall stopped the character short of the support's motion, which then
    /// overlaps it.
    pub(super) blocked: bool,
    /// The colliders of NPC bodies the lift ran into.
    pub(super) npc_body_hits: Vec<ColliderHandle>,
}

impl Lift {
    pub(super) fn none() -> Self {
        Self {
            carried: Vec3::ZERO,
            blocked: false,
            npc_body_hits: Vec::new(),
        }
    }
}

/// Moves the capsule from `start` by `delta` through `scene`, never further than the scene
/// allows. A delta the library would take for no motion is applied as it is: handed to the
/// library it would push the capsule out of whatever it overlaps instead.
pub(super) fn swept_lift(
    motion: &CharacterMotion,
    scene: &MoverScene,
    start: Vec3,
    delta: Vec3,
    dt: f32,
) -> Lift {
    let wanted = delta.length();
    if wanted <= ZERO_DESIRED {
        return Lift {
            carried: delta,
            ..Lift::none()
        };
    }
    let movement = motion.sweep(scene, start, delta, dt);
    let carried = movement.effective.translation;
    Lift {
        carried,
        blocked: carried.length() < wanted - ZERO_DESIRED,
        npc_body_hits: movement.npc_body_hits,
    }
}

/// What a character stands on after its step.
pub(super) struct SupportedFooting {
    pub(super) support: KinematicSupport,
    /// How far the capsule is glued down onto it; negative when a deck that rose into the
    /// capsule leaves it closer than the controller gap, which a walking step does not depenetrate.
    pub(super) drop: f32,
}

/// The kinematic body the capsule centred at `center` stands on, if any. A character that stood
/// on `previous` keeps it while the capsule floats no more than the snap length above it, which
/// also holds it at a seam where another body is as close; any other kinematic body is taken
/// when the capsule is within `acquisition_reach` of it. Either way the surface must be walkable
/// and no higher above `step_reference` than the character climbs. Static ground is never a
/// support.
pub(super) fn find_support(
    motion: &CharacterMotion,
    physics: &PhysicsContext,
    previous: Option<KinematicSupport>,
    center: Vec3,
    step_reference: f32,
    acquisition_reach: f32,
) -> Option<SupportedFooting> {
    let soles = motion.soles_below(center).y;
    let climbable = |footing: &StaticFooting| {
        footing.walkable && footing.height - step_reference <= motion.limits().step_up
    };
    let (support, footing) = previous
        .and_then(|support| {
            motion
                .footing_on_body(physics, center, soles, support.body)
                .filter(climbable)
                .map(|footing| (support, footing))
        })
        .or_else(|| {
            let footing = motion
                .static_footing(physics, center, soles)
                .filter(|footing| climbable(footing) && footing.gap <= acquisition_reach)?;
            let body = physics.kinematic_body_of(footing.collider)?;
            Some((KinematicSupport { body }, footing))
        })?;
    Some(SupportedFooting {
        support,
        drop: footing.gap - motion.limits().offset,
    })
}

#[cfg(test)]
mod tests {
    use rapier3d::prelude::*;

    use super::*;
    use crate::sim::FIXED_DT;
    use crate::sim::player::{PLAYER_SHAPE, SNAP_REACH, WALKING_LIMITS};

    const DECK_TOP: f32 = 10.0;
    const DECK_HALF: Vec3 = Vec3::new(50.0, 0.5, 50.0);
    const EPSILON: f32 = 1.0e-3;

    fn motion() -> CharacterMotion {
        CharacterMotion::new(PLAYER_SHAPE, WALKING_LIMITS)
    }

    fn deck_at(
        physics: &mut PhysicsContext,
        body: RigidBodyBuilder,
        centre_x: f32,
    ) -> RigidBodyHandle {
        let at = Vec3::new(centre_x, DECK_TOP - DECK_HALF.y, 0.0);
        let handle = physics.world.insert_body(body.translation(at));
        physics.world.insert_collider(
            ColliderBuilder::cuboid(DECK_HALF.x, DECK_HALF.y, DECK_HALF.z),
            Some(handle),
        );
        handle
    }

    fn physics_with(body: RigidBodyBuilder) -> (PhysicsContext, RigidBodyHandle) {
        let mut physics = PhysicsContext::new();
        let deck = deck_at(&mut physics, body, 0.0);
        physics.world.step();
        (physics, deck)
    }

    fn kinematic_deck() -> (PhysicsContext, RigidBodyHandle) {
        physics_with(RigidBodyBuilder::kinematic_position_based())
    }

    /// The centre of a capsule whose lowest point floats `gap` above the deck's top.
    fn centre_floating(gap: f32) -> Vec3 {
        Vec3::new(
            0.0,
            DECK_TOP + motion().origin_above_feet() + gap - WALKING_LIMITS.offset,
            0.0,
        )
    }

    fn support_at(
        physics: &PhysicsContext,
        previous: Option<KinematicSupport>,
        gap: f32,
    ) -> Option<SupportedFooting> {
        find_support(
            &motion(),
            physics,
            previous,
            centre_floating(gap),
            DECK_TOP,
            SNAP_REACH,
        )
    }

    #[test]
    fn a_kinematic_body_within_the_snap_reach_becomes_the_support_and_one_beyond_it_does_not() {
        let (physics, deck) = kinematic_deck();
        for gap in [0.0, WALKING_LIMITS.offset, SNAP_REACH - EPSILON] {
            let found = support_at(&physics, None, gap).unwrap_or_else(|| panic!("gap {gap}"));
            assert_eq!(found.support, KinematicSupport { body: deck });
        }
        for gap in [SNAP_REACH + EPSILON, 0.5] {
            assert!(support_at(&physics, None, gap).is_none(), "gap {gap}");
        }
    }

    #[test]
    fn a_support_is_kept_while_the_capsule_floats_within_the_snap_length_and_glued_back() {
        let (physics, deck) = kinematic_deck();
        let previous = Some(KinematicSupport { body: deck });
        let within = WALKING_LIMITS.snap_len - EPSILON;

        let kept = support_at(&physics, previous, within).expect("kept within the snap length");

        assert_eq!(kept.support.body, deck);
        assert!((kept.drop - (within - WALKING_LIMITS.offset)).abs() < EPSILON);
        assert!(support_at(&physics, previous, WALKING_LIMITS.snap_len + EPSILON).is_none());
    }

    #[test]
    fn a_support_that_floats_at_the_largest_gap_the_controller_leaves_is_kept() {
        let (physics, deck) = kinematic_deck();
        let previous = Some(KinematicSupport { body: deck });
        for gap in [SNAP_REACH - EPSILON, SNAP_REACH, SNAP_REACH + EPSILON] {
            assert!(support_at(&physics, previous, gap).is_some(), "gap {gap}");
        }
    }

    #[test]
    fn static_ground_is_never_a_support() {
        let (physics, _) = physics_with(RigidBodyBuilder::fixed());
        assert!(support_at(&physics, None, 0.0).is_none());
        assert!(support_at(&physics, None, WALKING_LIMITS.offset).is_none());
    }

    #[test]
    fn a_surface_that_stands_higher_than_the_step_limit_above_the_reference_is_no_support() {
        let (physics, _) = kinematic_deck();
        let found_from = |reference: f32| {
            find_support(
                &motion(),
                &physics,
                None,
                centre_floating(WALKING_LIMITS.offset),
                reference,
                SNAP_REACH,
            )
        };
        let step_up = WALKING_LIMITS.step_up;

        assert!(found_from(DECK_TOP - step_up + EPSILON).is_some());
        assert!(found_from(DECK_TOP - step_up - EPSILON).is_none());
    }

    #[test]
    fn a_body_the_capsule_stood_on_wins_at_a_seam_over_a_neighbour_that_is_as_close() {
        let mut physics = PhysicsContext::new();
        let left = deck_at(
            &mut physics,
            RigidBodyBuilder::kinematic_position_based(),
            -DECK_HALF.x,
        );
        let right = deck_at(
            &mut physics,
            RigidBodyBuilder::kinematic_position_based(),
            DECK_HALF.x,
        );
        physics.world.step();
        let on_the_seam = centre_floating(WALKING_LIMITS.offset);

        for (previous, expected) in [(left, left), (right, right)] {
            let found = find_support(
                &motion(),
                &physics,
                Some(KinematicSupport { body: previous }),
                on_the_seam,
                DECK_TOP,
                SNAP_REACH,
            )
            .expect("on the seam");
            assert_eq!(found.support.body, expected);
        }
    }

    fn physics_with_static_wall_overlapping_the_capsule() -> (PhysicsContext, RigidBodyHandle, Vec3)
    {
        let (mut physics, deck) = kinematic_deck();
        let start = centre_floating(WALKING_LIMITS.offset);
        let overlap = 0.3;
        let wall = physics.world.insert_body(
            RigidBodyBuilder::fixed()
                .translation(start + Vec3::X * (PLAYER_SHAPE.radius() - overlap + 5.0)),
        );
        physics
            .world
            .insert_collider(ColliderBuilder::cuboid(5.0, 30.0, 30.0), Some(wall));
        physics.world.step();
        (physics, deck, start)
    }

    #[test]
    fn a_lift_of_nothing_is_applied_as_it_is_and_not_as_a_push_out_of_what_overlaps() {
        let (physics, deck, start) = physics_with_static_wall_overlapping_the_capsule();
        let no_bodies = RigidBodySet::new();
        let scene = motion()
            .scene(&physics, Some(deck), &no_bodies)
            .without_support();

        let lift = swept_lift(&motion(), &scene, start, Vec3::ZERO, FIXED_DT);

        assert_eq!(lift.carried, Vec3::ZERO);
        assert!(!lift.blocked);
        let pushed_out = motion().sweep(&scene, start, Vec3::ZERO, FIXED_DT);
        assert!(
            pushed_out.effective.translation.length() > EPSILON,
            "the library pushes the capsule out of the wall: {:?}",
            pushed_out.effective.translation
        );
    }

    #[test]
    fn a_lift_goes_through_the_collider_of_its_own_support_and_not_through_a_ceiling() {
        let (mut physics, deck) = kinematic_deck();
        let start = centre_floating(WALKING_LIMITS.offset);
        let head = start.y + PLAYER_SHAPE.segment()[1].y + PLAYER_SHAPE.radius();
        let clearance = 1.0;
        let ceiling = physics
            .world
            .insert_body(RigidBodyBuilder::fixed().translation(Vec3::new(
                0.0,
                head + clearance + 0.5,
                0.0,
            )));
        physics
            .world
            .insert_collider(ColliderBuilder::cuboid(50.0, 0.5, 50.0), Some(ceiling));
        physics.world.step();
        let no_bodies = RigidBodySet::new();
        let walk = motion().scene(&physics, Some(deck), &no_bodies);
        let lifting = walk.without_support();
        let down = -Vec3::Y * 0.4;
        let up = Vec3::Y * 3.0;

        let sinking = swept_lift(&motion(), &lifting, start, down, FIXED_DT);
        let against_the_support = swept_lift(&motion(), &walk, start, down, FIXED_DT);
        let rising = swept_lift(&motion(), &lifting, start, up, FIXED_DT);

        assert!(sinking.carried.abs_diff_eq(down, EPSILON) && !sinking.blocked);
        assert!(
            against_the_support.blocked,
            "a scene that sees the support stops it: {:?}",
            against_the_support.carried
        );
        assert!(rising.blocked && rising.carried.y > 0.0 && rising.carried.y < up.y);
    }
}
