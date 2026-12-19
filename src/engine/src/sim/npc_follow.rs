//! Turns the path of an AI agent into the orders of its capsule body: walk towards the next
//! corner at the speed of the gait, turn no faster than the actor turns, and stand on the last
//! corner. The follower keeps no position. Each tick it reads where the body actually is, so a
//! body that is blocked or pushed off its line neither skips a corner nor arrives early.

use std::sync::Arc;

use glam::{Vec2, Vec3};

use super::npc_body::{NpcBodyState, NpcOrder};
use crate::bethesda_space::{turn_yaw_towards, yaw_towards};

/// How a path is followed, in engine units and radians per second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FollowRates {
    /// Walking speed of the gait.
    pub speed: f32,
    pub turning_speed: f32,
}

/// What a follower asks of the body for one tick, and how far along the path it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Follow {
    pub order: NpcOrder,
    /// The corner walked towards; the last one once the path has ended.
    pub next_corner: usize,
    /// The body is standing on the last corner.
    pub ended: bool,
    /// The body reached the last corner at this tick: true once per path.
    pub arrived: bool,
}

/// Follows one path at a time; a different path (not the same allocation) starts over at its
/// first corner.
#[derive(Default)]
pub struct PathFollower {
    path: Option<Arc<[Vec3]>>,
    next: usize,
    ended: bool,
    reported_invalid_feet: bool,
    /// The adopted path has a corner that is not a real point: it is not walked at all.
    has_invalid_corner: bool,
}

/// How far along a path a carrier has got: what another carrier needs to take it over.
#[derive(Debug, Clone)]
pub struct PathProgress {
    pub corners: Arc<[Vec3]>,
    /// The corner walked towards; the last one once the path has ended.
    pub next: usize,
    pub ended: bool,
}

impl PathFollower {
    /// A follower that takes `progress` over as it is: the path goes on at its corner, and an ended
    /// path stays ended.
    pub fn resumed(progress: &PathProgress) -> Self {
        let mut follower = Self::default();
        follower.adopt(&progress.corners);
        let last = progress.corners.len().saturating_sub(1);
        follower.next = progress.next.min(last);
        follower.ended = progress.ended && !progress.corners.is_empty();
        follower
    }

    /// How far along its path the follower is; `None` before it has followed one.
    pub fn progress(&self) -> Option<PathProgress> {
        self.path.as_ref().map(|corners| PathProgress {
            corners: Arc::clone(corners),
            next: self.next,
            ended: self.ended,
        })
    }

    /// The order for the next fixed step of a body standing as `body` says, along `corners`.
    /// Holds while the body is not placed on the scene yet, while its position is not a real
    /// point, while the path has a corner that is not, and once the path has ended.
    pub fn step(
        &mut self,
        corners: &Arc<[Vec3]>,
        body: &NpcBodyState,
        rates: FollowRates,
        dt: f32,
    ) -> Follow {
        self.adopt(corners);
        let positioned = body.placed && self.positioned_finitely(body) && !self.has_invalid_corner;
        let mut arrived = false;
        if positioned {
            arrived = self.pass_corners(body.feet, body.footprint);
        }
        let order = match corners.get(self.next) {
            Some(&corner) if positioned && !self.ended => {
                steer(body, corner, rates, dt).unwrap_or(NpcOrder::Hold)
            }
            _ => NpcOrder::Hold,
        };
        Follow {
            order,
            next_corner: self.next,
            ended: self.ended,
            arrived,
        }
    }

    /// Whether the body stands at a real position; a body that does not is held and, until it
    /// recovers, reported once instead of every tick.
    fn positioned_finitely(&mut self, body: &NpcBodyState) -> bool {
        let finite = body.feet.is_finite();
        if !finite && !self.reported_invalid_feet {
            tracing::warn!(
                "NPC path follower: the body stands at {}, holding it",
                body.feet
            );
        }
        self.reported_invalid_feet = !finite;
        finite
    }

    fn adopt(&mut self, corners: &Arc<[Vec3]>) {
        if self
            .path
            .as_ref()
            .is_none_or(|path| !Arc::ptr_eq(path, corners))
        {
            self.path = Some(Arc::clone(corners));
            self.next = 0;
            self.ended = false;
            self.has_invalid_corner = corners.iter().any(|corner| !corner.is_finite());
            if self.has_invalid_corner {
                tracing::warn!(
                    "NPC path follower: a path has a corner that is not a real point, holding the body"
                );
            }
        }
    }

    /// Moves on past every corner that lies within the body's `footprint` horizontally, as a
    /// body stopped by a wall the corner hugs can come no closer; returns whether that ended the
    /// path.
    fn pass_corners(&mut self, feet: Vec3, footprint: f32) -> bool {
        let Some(corners) = self.path.as_ref() else {
            return false;
        };
        while !self.ended {
            let Some(&corner) = corners.get(self.next) else {
                break;
            };
            if horizontal_offset(feet, corner).length() > footprint {
                break;
            }
            if self.next + 1 == corners.len() {
                self.ended = true;
                return true;
            }
            self.next += 1;
        }
        false
    }
}

/// Walks the body straight at `corner`, slowing for the last tick before it so that it
/// never steps past. `None` when the body is already on it.
fn steer(body: &NpcBodyState, corner: Vec3, rates: FollowRates, dt: f32) -> Option<NpcOrder> {
    let offset = horizontal_offset(body.feet, corner);
    let distance = offset.length();
    let heading = yaw_towards(Vec3::new(offset.x, 0.0, offset.y))?;
    Some(NpcOrder::Move {
        velocity: offset / distance * rates.speed.min(distance / dt),
        yaw: turn_yaw_towards(body.yaw, heading, rates.turning_speed * dt),
        solid: false,
    })
}

fn horizontal_offset(from: Vec3, to: Vec3) -> Vec2 {
    Vec2::new(to.x - from.x, to.z - from.z)
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use super::*;
    use crate::sim::FIXED_DT;
    use crate::sim::SimWorld;
    use crate::sim::character_motion::CharacterShape;
    use crate::sim::collision::CellColliderBatch;
    use crate::sim::npc_body::NpcBodyId;
    use crate::sim::player::{PLAYER_SHAPE, WALKING_LIMITS};
    use crate::sim::test_world::{Prop, flat_world, prop_box, tick, world_in, world_with};

    const BODY: NpcBodyId = NpcBodyId(3);
    const RATES: FollowRates = FollowRates {
        speed: 30.0,
        turning_speed: std::f32::consts::TAU,
    };
    const FOOTPRINT: f32 = PLAYER_SHAPE.radius() + WALKING_LIMITS.offset;

    fn path(corners: &[Vec3]) -> Arc<[Vec3]> {
        corners.into()
    }

    fn standing(feet: Vec3, yaw: f32) -> NpcBodyState {
        NpcBodyState {
            feet,
            yaw,
            grounded: true,
            placed: true,
            footprint: FOOTPRINT,
            resident: true,
        }
    }

    fn spawn_at(sim: &mut SimWorld, feet: Vec3) {
        sim.spawn_npc_body(BODY, feet, 0.0, PLAYER_SHAPE, WALKING_LIMITS);
        tick(sim, 5);
    }

    /// Follows `corners` for `ticks` fixed steps the way the AI will: read the body, order, step.
    fn follow(
        sim: &mut SimWorld,
        follower: &mut PathFollower,
        corners: &Arc<[Vec3]>,
        ticks: u32,
    ) -> Vec<Follow> {
        (0..ticks)
            .map(|_| {
                let body = sim.npc_body_state(BODY).unwrap();
                let followed = follower.step(corners, &body, RATES, FIXED_DT);
                sim.set_npc_order(BODY, followed.order);
                tick(sim, 1);
                followed
            })
            .collect()
    }

    #[test]
    fn a_body_follows_a_two_corner_path_on_flat_ground_and_arrives_once() {
        let mut sim = flat_world();
        let start = Vec3::new(100.0, 0.0, -100.0);
        let end = Vec3::new(130.0, 0.0, -140.0);
        spawn_at(&mut sim, start);
        let corners = path(&[start, Vec3::new(130.0, 0.0, -100.0), end]);

        let followed = follow(&mut sim, &mut PathFollower::default(), &corners, 300);

        let body = sim.npc_body_state(BODY).unwrap();
        assert!(
            (body.feet.x - end.x).hypot(body.feet.z - end.z) <= FOOTPRINT,
            "{body:?}"
        );
        assert_eq!(followed.iter().filter(|step| step.arrived).count(), 1);
        let last = followed.last().unwrap();
        assert!(last.ended && last.order == NpcOrder::Hold, "{last:?}");
        // The last leg heads for engine -Z, which is yaw 0. The turn onto it ends a footprint
        // before the corner, so the body arrives a few degrees short of the heading.
        assert!(body.yaw.abs() < 0.1, "{}", body.yaw);
    }

    #[test]
    fn a_body_stopped_by_a_wall_makes_no_progress_and_no_corner_is_skipped() {
        let wall = prop_box(
            "meshes\\wall.glb",
            Vec3::new(310.0, 10.0, -100.0),
            Vec3::new(10.0, 10.0, 60.0),
        );
        let mut sim = world_with(&[wall]);
        let start = Vec3::new(200.0, 0.0, -100.0);
        spawn_at(&mut sim, start);
        let corners = path(&[
            start,
            Vec3::new(400.0, 0.0, -100.0),
            Vec3::new(400.0, 0.0, -140.0),
        ]);
        let mut follower = PathFollower::default();

        follow(&mut sim, &mut follower, &corners, 240);
        let stopped = sim.npc_body_state(BODY).unwrap().feet;
        let later = follow(&mut sim, &mut follower, &corners, 120);

        assert!(stopped.x > 280.0 && stopped.x < 300.0, "{stopped}");
        let still = sim.npc_body_state(BODY).unwrap().feet;
        assert!(still.distance(stopped) < 0.05, "{stopped} -> {still}");
        assert!(
            later
                .iter()
                .all(|step| step.next_corner == 1 && !step.ended && !step.arrived),
            "{:?}",
            later.last()
        );
    }

    fn wall_facing_west_at(x: f32) -> Prop {
        prop_box(
            "meshes\\wall.glb",
            Vec3::new(x + 10.0, 10.0, -100.0),
            Vec3::new(10.0, 10.0, 60.0),
        )
    }

    #[test]
    fn a_last_corner_just_in_front_of_a_wall_is_arrived_on() {
        let mut sim = world_with(&[wall_facing_west_at(300.0)]);
        let start = Vec3::new(200.0, 0.0, -100.0);
        spawn_at(&mut sim, start);
        let corners = path(&[start, Vec3::new(299.0, 0.0, -100.0)]);

        let followed = follow(&mut sim, &mut PathFollower::default(), &corners, 400);

        let body = sim.npc_body_state(BODY).unwrap();
        assert!(
            followed.iter().any(|step| step.arrived),
            "stopped at {} of 299, {:?}",
            body.feet.x,
            followed.last()
        );
    }

    #[test]
    fn a_corner_in_the_inner_angle_of_two_walls_is_arrived_on() {
        let north_wall = prop_box(
            "meshes\\north_wall.glb",
            Vec3::new(255.0, 10.0, -120.0),
            Vec3::new(60.0, 10.0, 10.0),
        );
        let mut sim = world_with(&[wall_facing_west_at(300.0), north_wall]);
        let start = Vec3::new(200.0, 0.0, -100.0);
        spawn_at(&mut sim, start);
        let corners = path(&[start, Vec3::new(299.0, 0.0, -109.0)]);

        let followed = follow(&mut sim, &mut PathFollower::default(), &corners, 400);

        let body = sim.npc_body_state(BODY).unwrap();
        assert!(
            followed.iter().any(|step| step.arrived),
            "stopped at {}, {:?}",
            body.feet,
            followed.last()
        );
    }

    #[test]
    #[ignore = "pins the open case: the apex of the inner angle lies a footprint times the square root of two from a body stopped by both walls; a blocked-progress rule (stuck handling) is to settle it"]
    fn a_corner_on_the_apex_of_two_walls_is_arrived_on() {
        let north_wall = prop_box(
            "meshes\\north_wall.glb",
            Vec3::new(255.0, 10.0, -120.0),
            Vec3::new(60.0, 10.0, 10.0),
        );
        let mut sim = world_with(&[wall_facing_west_at(300.0), north_wall]);
        let start = Vec3::new(200.0, 0.0, -100.0);
        spawn_at(&mut sim, start);
        let corners = path(&[start, Vec3::new(300.0, 0.0, -110.0)]);

        let followed = follow(&mut sim, &mut PathFollower::default(), &corners, 400);

        assert!(
            followed.iter().any(|step| step.arrived),
            "{:?}",
            followed.last()
        );
    }

    #[test]
    fn a_body_whose_position_is_not_a_number_arrives_nowhere_and_is_held() {
        let corners = path(&[Vec3::new(5.0, 0.0, 0.0), Vec3::new(9.0, 0.0, 0.0)]);
        let mut follower = PathFollower::default();

        for feet in [
            Vec3::new(f32::NAN, 0.0, 0.0),
            Vec3::new(0.0, 0.0, f32::INFINITY),
        ] {
            let followed = follower.step(&corners, &standing(feet, 0.0), RATES, FIXED_DT);

            assert!(!followed.arrived && !followed.ended, "{followed:?}");
            assert_eq!(followed.next_corner, 0);
            assert_eq!(followed.order, NpcOrder::Hold);
        }
    }

    #[test]
    fn a_path_with_a_corner_that_is_not_a_real_point_is_not_walked_and_arrives_nowhere() {
        let ahead = Vec3::new(30.0, 0.0, 0.0);
        for corners in [
            path(&[Vec3::NAN]),
            path(&[Vec3::new(f32::INFINITY, 0.0, 0.0)]),
            path(&[Vec3::ZERO, Vec3::NAN, ahead]),
        ] {
            let mut follower = PathFollower::default();

            for _ in 0..2 {
                let followed = follower.step(&corners, &standing(Vec3::ZERO, 0.0), RATES, FIXED_DT);

                assert!(!followed.arrived && !followed.ended, "{followed:?}");
                assert_eq!(followed.order, NpcOrder::Hold);
            }
        }
    }

    #[test]
    fn a_body_whose_position_recovers_resumes_the_path_where_it_was() {
        let corners = path(&[Vec3::ZERO, Vec3::new(20.0, 0.0, 0.0)]);
        let mut follower = PathFollower::default();

        follower.step(&corners, &standing(Vec3::NAN, 0.0), RATES, FIXED_DT);
        let followed = follower.step(&corners, &standing(Vec3::ZERO, 0.0), RATES, FIXED_DT);

        assert_eq!(followed.next_corner, 1);
        assert!(
            matches!(followed.order, NpcOrder::Move { .. }),
            "{followed:?}"
        );
    }

    struct WarningCounter(Arc<std::sync::atomic::AtomicUsize>);

    impl tracing::Subscriber for WarningCounter {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() == tracing::Level::WARN {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[test]
    fn a_body_at_no_real_point_is_reported_once_per_stretch_of_bad_positions() {
        let corners = path(&[Vec3::ZERO, Vec3::new(20.0, 0.0, 0.0)]);
        let warnings = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut follower = PathFollower::default();

        tracing::subscriber::with_default(WarningCounter(Arc::clone(&warnings)), || {
            let mut steps = |feet: Vec3| {
                follower.step(&corners, &standing(feet, 0.0), RATES, FIXED_DT);
                warnings.load(std::sync::atomic::Ordering::SeqCst)
            };

            assert_eq!(steps(Vec3::ZERO), 0);
            assert_eq!(steps(Vec3::NAN), 1);
            assert_eq!(steps(Vec3::NAN), 1);
            assert_eq!(steps(Vec3::ZERO), 1);
            assert_eq!(steps(Vec3::NAN), 2);
        });
    }

    #[test]
    fn a_body_that_recovers_resumes_at_the_corner_it_had_reached_and_keeps_an_ended_path_ended() {
        let corners = path(&[
            Vec3::ZERO,
            Vec3::new(20.0, 0.0, 0.0),
            Vec3::new(40.0, 0.0, 0.0),
        ]);
        let mut follower = PathFollower::default();
        let on = |x: f32| standing(Vec3::new(x, 0.0, 0.0), 0.0);

        assert_eq!(
            follower
                .step(&corners, &on(0.0), RATES, FIXED_DT)
                .next_corner,
            1
        );
        follower.step(&corners, &standing(Vec3::NAN, 0.0), RATES, FIXED_DT);
        let resumed = follower.step(&corners, &on(20.0), RATES, FIXED_DT);
        let arrived = follower.step(&corners, &on(40.0), RATES, FIXED_DT);
        follower.step(&corners, &standing(Vec3::NAN, 0.0), RATES, FIXED_DT);
        let still_ended = follower.step(&corners, &on(0.0), RATES, FIXED_DT);

        assert_eq!(resumed.next_corner, 2);
        assert!(arrived.arrived && arrived.ended);
        assert!(still_ended.ended && !still_ended.arrived);
        assert_eq!(still_ended.order, NpcOrder::Hold);
    }

    #[test]
    fn a_follower_resumed_with_the_progress_of_another_carrier_goes_on_where_it_got() {
        let corners = path(&[
            Vec3::ZERO,
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(20.0, 0.0, 0.0),
        ]);
        let mut resumed = PathFollower::resumed(&PathProgress {
            corners: Arc::clone(&corners),
            next: 2,
            ended: false,
        });

        let followed = resumed.step(
            &corners,
            &standing(Vec3::new(5.0, 0.0, 0.0), 0.0),
            RATES,
            FIXED_DT,
        );
        assert_eq!(followed.next_corner, 2);
        assert!(matches!(followed.order, NpcOrder::Move { .. }));
        let progress = resumed.progress().unwrap();
        assert!(Arc::ptr_eq(&progress.corners, &corners));
        assert_eq!((progress.next, progress.ended), (2, false));

        let mut ended = PathFollower::resumed(&PathProgress {
            ended: true,
            ..progress
        });
        let followed = ended.step(
            &corners,
            &standing(Vec3::new(20.0, 0.0, 0.0), 0.0),
            RATES,
            FIXED_DT,
        );
        assert!(followed.ended && !followed.arrived);
        assert_eq!(followed.order, NpcOrder::Hold);
        assert!(PathFollower::default().progress().is_none());
    }

    fn spawn_shaped(sim: &mut SimWorld, feet: Vec3, radius: f32) {
        spawn_with_shape(sim, feet, CharacterShape::upright(6.0 * radius, radius));
    }

    fn spawn_with_shape(sim: &mut SimWorld, feet: Vec3, shape: CharacterShape) {
        sim.spawn_npc_body(BODY, feet, 0.0, shape, WALKING_LIMITS);
        tick(sim, 5);
    }

    fn gap_between_walls(gap: f32) -> [Prop; 2] {
        let half_depth = 25.0;
        [
            prop_box(
                "meshes\\wall_a.glb",
                Vec3::new(310.0, 10.0, -100.0 - gap / 2.0 - half_depth),
                Vec3::new(10.0, 10.0, half_depth),
            ),
            prop_box(
                "meshes\\wall_b.glb",
                Vec3::new(310.0, 10.0, -100.0 + gap / 2.0 + half_depth),
                Vec3::new(10.0, 10.0, half_depth),
            ),
        ]
    }

    #[test]
    fn a_body_follows_a_path_through_a_gap_a_little_wider_than_itself() {
        let mut sim = world_with(&gap_between_walls(10.0));
        let start = Vec3::new(200.0, 0.0, -90.0);
        spawn_at(&mut sim, start);
        let corners = path(&[
            start,
            Vec3::new(310.0, 0.0, -100.0),
            Vec3::new(400.0, 0.0, -100.0),
        ]);

        let followed = follow(&mut sim, &mut PathFollower::default(), &corners, 500);

        let body = sim.npc_body_state(BODY).unwrap();
        assert!(followed.iter().any(|step| step.arrived), "{body:?}");
        assert!(body.feet.x > 330.0, "{body:?}");
    }

    #[test]
    fn a_body_of_any_size_rounds_a_wall_corner_the_path_hugs_and_arrives_beyond_it() {
        for radius in [2.5_f32, 10.0, 25.0] {
            let wall = prop_box(
                "meshes\\wall.glb",
                Vec3::new(360.0, 10.0, -160.0),
                Vec3::new(60.0, 10.0, 50.0),
            );
            let mut sim = world_with(&[wall]);
            let start = Vec3::new(200.0, 0.0, -100.0);
            spawn_shaped(&mut sim, start, radius);
            let corners = path(&[
                start,
                Vec3::new(300.0, 0.0, -110.0),
                Vec3::new(400.0, 0.0, -110.0),
            ]);

            let followed = follow(&mut sim, &mut PathFollower::default(), &corners, 800);

            let body = sim.npc_body_state(BODY).unwrap();
            assert!(
                followed.iter().any(|step| step.arrived),
                "radius {radius}: {body:?}"
            );
            assert!(body.feet.x > 380.0, "radius {radius}: {body:?}");
        }
    }

    #[test]
    fn a_body_with_a_sideways_capsule_rounds_a_wall_corner_the_path_hugs_as_well() {
        let half = Vec3::Z * 12.0;
        let sideways = CharacterShape::oriented(-half, half, 2.5);
        let wall = prop_box(
            "meshes\\wall.glb",
            Vec3::new(360.0, 10.0, -160.0),
            Vec3::new(60.0, 10.0, 50.0),
        );
        let mut sim = world_with(&[wall]);
        let start = Vec3::new(200.0, 0.0, -100.0);
        spawn_with_shape(&mut sim, start, sideways);
        let corners = path(&[
            start,
            Vec3::new(300.0, 0.0, -110.0),
            Vec3::new(400.0, 0.0, -110.0),
        ]);

        let followed = follow(&mut sim, &mut PathFollower::default(), &corners, 800);

        let body = sim.npc_body_state(BODY).unwrap();
        assert!(followed.iter().any(|step| step.arrived), "{body:?}");
        assert!(body.feet.x > 380.0, "{body:?}");
        assert_eq!(body.footprint, 12.0 + 2.5 + WALKING_LIMITS.offset);
    }

    #[test]
    fn a_body_not_yet_placed_is_held_and_consumes_no_corner() {
        let mut sim = world_in(CellColliderBatch::default(), &[]);
        let start = Vec3::new(200.0, 40.0, -100.0);
        sim.spawn_npc_body(BODY, start, 0.0, PLAYER_SHAPE, WALKING_LIMITS);
        sim.set_npc_order(BODY, NpcOrder::Hold);
        let corners = path(&[start, Vec3::new(260.0, 40.0, -100.0)]);
        let body = NpcBodyState {
            placed: false,
            ..sim.npc_body_state(BODY).unwrap()
        };
        let mut follower = PathFollower::default();

        for _ in 0..5 {
            let followed = follower.step(&corners, &body, RATES, FIXED_DT);
            assert_eq!(followed.order, NpcOrder::Hold);
            assert_eq!(followed.next_corner, 0);
            assert!(!followed.arrived);
        }
        let placed = NpcBodyState {
            placed: true,
            ..body
        };
        let followed = follower.step(&corners, &placed, RATES, FIXED_DT);
        assert!(
            matches!(followed.order, NpcOrder::Move { .. }),
            "{followed:?}"
        );
        assert_eq!(followed.next_corner, 1);
    }

    #[test]
    fn the_facing_turns_by_no_more_than_the_turning_speed_per_tick() {
        let rates = FollowRates {
            turning_speed: FRAC_PI_2,
            ..RATES
        };
        let corners = path(&[Vec3::ZERO, Vec3::new(500.0, 0.0, 0.0)]);
        let mut body = standing(Vec3::ZERO, 0.0);
        let mut follower = PathFollower::default();
        let most = FRAC_PI_2 * FIXED_DT;

        let mut yaws = Vec::new();
        for _ in 0..60 {
            let NpcOrder::Move { yaw, .. } = follower.step(&corners, &body, rates, FIXED_DT).order
            else {
                panic!("the body should be walking");
            };
            assert!((yaw - body.yaw).abs() <= most + 1e-6);
            body.yaw = yaw;
            yaws.push(yaw);
        }

        // East is a quarter turn clockwise seen from above, yaw -PI/2: reached after one second.
        assert!((yaws[0] + most).abs() < 1e-6);
        assert!((yaws[59] + FRAC_PI_2).abs() < 1e-4, "{}", yaws[59]);
    }

    #[test]
    fn the_body_walks_at_the_gait_speed_and_slows_only_to_stop_on_a_corner() {
        let corners = path(&[Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)]);
        let mut follower = PathFollower::default();
        let speed_of = |follower: &mut PathFollower, x: f32| match follower
            .step(
                &corners,
                &NpcBodyState {
                    footprint: 0.01,
                    ..standing(Vec3::new(x, 0.0, 0.0), -FRAC_PI_2)
                },
                RATES,
                FIXED_DT,
            )
            .order
        {
            NpcOrder::Move { velocity, .. } => velocity.length(),
            NpcOrder::Hold | NpcOrder::Face { .. } => panic!("held at x = {x}"),
        };

        assert!((speed_of(&mut follower, 0.0) - RATES.speed).abs() < 1e-4);
        // 0.2 units short of the end at 30 units per second would overshoot in one tick.
        let near = speed_of(&mut follower, 9.8);
        assert!((near * FIXED_DT - 0.2).abs() < 1e-4, "{near}");
    }

    #[test]
    fn an_empty_path_holds_and_reports_nothing() {
        let followed =
            PathFollower::default().step(&path(&[]), &standing(Vec3::ZERO, 0.0), RATES, FIXED_DT);

        assert_eq!(followed.order, NpcOrder::Hold);
        assert_eq!(followed.next_corner, 0);
        assert!(!followed.arrived && !followed.ended, "{followed:?}");
    }

    #[test]
    fn a_one_corner_path_is_walked_to_and_arrived_on() {
        let corners = path(&[Vec3::new(10.0, 0.0, 0.0)]);
        let mut follower = PathFollower::default();

        let walking = follower.step(&corners, &standing(Vec3::ZERO, 0.0), RATES, FIXED_DT);
        let arrived = follower.step(
            &corners,
            &standing(Vec3::new(9.8, 0.0, 0.0), 0.0),
            RATES,
            FIXED_DT,
        );

        assert!(matches!(walking.order, NpcOrder::Move { .. }) && !walking.arrived);
        assert!(arrived.arrived && arrived.ended && arrived.order == NpcOrder::Hold);
        assert_eq!(arrived.next_corner, 0);
    }

    #[test]
    fn corners_above_and_below_the_body_are_passed_by_their_horizontal_distance() {
        let corners = path(&[
            Vec3::new(0.0, 30.0, 0.0),
            Vec3::new(20.0, -30.0, 0.0),
            Vec3::new(40.0, 0.0, 0.0),
        ]);
        let mut follower = PathFollower::default();

        let first = follower.step(&corners, &standing(Vec3::ZERO, 0.0), RATES, FIXED_DT);
        let second = follower.step(
            &corners,
            &standing(Vec3::new(20.0, 0.0, 0.0), 0.0),
            RATES,
            FIXED_DT,
        );

        assert_eq!(first.next_corner, 1);
        let NpcOrder::Move { velocity, .. } = first.order else {
            panic!("{first:?}");
        };
        assert!(
            (velocity - Vec2::new(RATES.speed, 0.0)).length() < 1e-3,
            "{velocity}"
        );
        assert_eq!(second.next_corner, 2);
        assert!(!second.ended);
    }

    #[test]
    fn duplicate_consecutive_corners_are_all_passed_in_one_step() {
        let corners = path(&[
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::new(10.0, 0.0, 0.0),
        ]);

        let followed =
            PathFollower::default().step(&corners, &standing(Vec3::ZERO, 0.0), RATES, FIXED_DT);

        assert_eq!(followed.next_corner, 3);
        assert!(matches!(followed.order, NpcOrder::Move { .. }));
    }

    #[test]
    fn a_body_already_on_the_last_corner_arrives_in_the_first_step_and_holds() {
        let corners = path(&[Vec3::new(5.2, 0.0, 4.0), Vec3::new(5.0, 0.0, 4.0)]);

        let followed = PathFollower::default().step(
            &corners,
            &standing(Vec3::new(5.0, 7.0, 4.0), 0.0),
            RATES,
            FIXED_DT,
        );

        assert!(followed.arrived && followed.ended, "{followed:?}");
        assert_eq!(followed.next_corner, 1);
        assert_eq!(followed.order, NpcOrder::Hold);
    }

    #[test]
    fn a_body_that_is_moved_off_the_last_corner_after_arriving_stays_held() {
        let corners = path(&[Vec3::new(4.8, 0.0, 0.0), Vec3::new(5.0, 0.0, 0.0)]);
        let mut follower = PathFollower::default();
        follower.step(
            &corners,
            &standing(Vec3::new(5.0, 0.0, 0.0), 0.0),
            RATES,
            FIXED_DT,
        );

        let pushed = follower.step(
            &corners,
            &standing(Vec3::new(25.0, 0.0, 0.0), 0.0),
            RATES,
            FIXED_DT,
        );

        assert!(pushed.ended && !pushed.arrived);
        assert_eq!(pushed.order, NpcOrder::Hold);
    }

    /// One AI order per drawn frame, applied for every fixed substep that frame owes (an
    /// accumulator of at most four), as the game loop does. Returns every follow result and the
    /// furthest the body strayed from the straight legs of the path.
    fn walk_with_frames(corners: &Arc<[Vec3]>, frame_dts: &[f32]) -> (Vec<Follow>, SimWorld) {
        let mut sim = flat_world();
        spawn_at(&mut sim, corners[0]);
        let mut follower = PathFollower::default();
        let (mut owed, mut results) = (0.0_f32, Vec::new());
        for &frame_dt in frame_dts {
            let body = sim.npc_body_state(BODY).unwrap();
            let followed = follower.step(corners, &body, RATES, frame_dt);
            sim.set_npc_order(BODY, followed.order);
            owed += frame_dt;
            let substeps = ((owed / FIXED_DT) as u32).min(4);
            owed -= substeps as f32 * FIXED_DT;
            tick(&mut sim, substeps);
            results.push(followed);
        }
        (results, sim)
    }

    #[test]
    fn a_multi_corner_path_is_walked_to_its_end_at_any_even_or_uneven_frame_rate() {
        let corners = path(&[
            Vec3::new(100.0, 0.0, -100.0),
            Vec3::new(130.0, 0.0, -100.0),
            Vec3::new(130.0, 0.0, -130.0),
            Vec3::new(110.0, 0.0, -130.0),
        ]);
        let end = corners[3];
        let uneven = [
            1.0 / 30.0,
            1.0 / 144.0,
            1.0 / 60.0,
            1.0 / 20.0,
            1.0 / 240.0,
            1.0 / 90.0,
        ];
        let schedules: Vec<(f32, Vec<f32>)> = [15.0_f32, 30.0, 60.0, 144.0, 240.0]
            .iter()
            .map(|fps| (*fps, vec![1.0 / fps; (8.0 * fps) as usize]))
            .chain([(0.0, uneven.iter().copied().cycle().take(900).collect())])
            .collect();

        for (fps, frame_dts) in schedules {
            let (results, sim) = walk_with_frames(&corners, &frame_dts);

            let body = sim.npc_body_state(BODY).unwrap();
            assert!(body.feet.distance(end) <= FOOTPRINT, "{fps}: {body:?}");
            assert_eq!(results.iter().filter(|r| r.arrived).count(), 1, "{fps}");
            assert!(results.last().unwrap().ended, "{fps}");
            let visited: Vec<usize> = results.iter().map(|r| r.next_corner).collect();
            assert!(
                visited.windows(2).all(|w| w[1] - w[0] <= 1 && w[1] >= w[0]),
                "{fps}"
            );
        }
    }

    #[test]
    fn a_corner_exactly_the_footprint_away_is_passed() {
        let corners = path(&[Vec3::new(FOOTPRINT, 0.0, 0.0), Vec3::new(9.0, 0.0, 0.0)]);

        let followed =
            PathFollower::default().step(&corners, &standing(Vec3::ZERO, 0.0), RATES, FIXED_DT);

        assert_eq!(followed.next_corner, 1);
    }

    #[test]
    fn a_different_path_starts_at_its_first_corner_however_far_the_last_one_got() {
        let first = path(&[Vec3::new(50.0, 0.0, 0.0), Vec3::new(90.0, 0.0, 0.0)]);
        let second = path(&[Vec3::new(0.0, 0.0, -40.0), Vec3::new(5.0, 0.0, -40.0)]);
        let mut follower = PathFollower::default();
        let on_second_corner = standing(Vec3::new(50.0, 0.0, 0.0), 0.0);
        assert_eq!(
            follower
                .step(&first, &on_second_corner, RATES, FIXED_DT)
                .next_corner,
            1
        );

        let restarted = follower.step(&second, &on_second_corner, RATES, FIXED_DT);

        assert_eq!(restarted.next_corner, 0);
    }

    #[test]
    fn a_different_path_starts_over_and_the_same_path_is_continued() {
        let first = path(&[Vec3::ZERO, Vec3::new(5.0, 0.0, 0.0)]);
        let second = path(&[Vec3::ZERO, Vec3::new(5.0, 0.0, 0.0)]);
        let mut follower = PathFollower::default();
        let at_start = standing(Vec3::ZERO, 0.0);
        let at_end = standing(Vec3::new(5.0, 0.0, 0.0), 0.0);

        follower.step(&first, &at_start, RATES, FIXED_DT);
        let ended = follower.step(&first, &at_end, RATES, FIXED_DT);
        let still_ended = follower.step(&first, &at_end, RATES, FIXED_DT);
        let restarted = follower.step(&second, &at_start, RATES, FIXED_DT);

        assert!(ended.arrived && ended.ended);
        assert!(still_ended.ended && !still_ended.arrived);
        assert!(!restarted.ended && restarted.next_corner == 1);
    }
}
