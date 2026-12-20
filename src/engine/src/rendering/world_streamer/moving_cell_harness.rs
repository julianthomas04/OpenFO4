//! A real `SimWorld` holding the converted collision of an installed interior, with one placed
//! object's clips driving its kinematic bodies the way the game does. Shared by the real-install
//! tests that put a player next to moving collision.

use glam::Vec3;

use super::real_install::InstalledInterior;
use crate::bethesda_space;
use crate::rendering::animated_objects::{
    AnimatedObjectEvent, AnimatedObjects, AnimatedRefr, PlayedClip,
};
use crate::sim::{
    CENTER_ABOVE_FEET, EntityId, EyeHeights, FIXED_DT, KinematicPose, PlayerMovement, SimCommand,
    SimWorld, WorldClock,
};

/// Bethesda units: travel per step at or below this is contact jitter.
pub(super) const REST_JITTER: f32 = 0.05;
pub(super) const MAX_REST_TICKS: u32 = 120;
pub(super) const MAX_COLLIDER_TICKS: u32 = 600;
/// A ray this long reaches every surface of the cell from any height inside it.
const PROBE_REACH: f32 = 10_000.0;

/// The animated placement of `entity`, taken out of `cell`.
pub(super) fn take_animated(cell: &mut InstalledInterior, entity: EntityId) -> AnimatedRefr {
    let index = cell
        .animated_refs
        .iter()
        .position(|refr| refr.entity == entity)
        .unwrap_or_else(|| panic!("the cell has no animated object for {entity:?}"));
    cell.animated_refs.swap_remove(index)
}

pub(super) struct MovingCell {
    pub(super) sim: SimWorld,
    pub(super) objects: AnimatedObjects,
}

impl MovingCell {
    /// The collision of `cell` in interior mode, with `animated` as its one animated object.
    pub(super) fn new(cell: InstalledInterior, animated: AnimatedRefr) -> Self {
        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.apply(SimCommand::SetInteriorMode(true));
        sim.apply(SimCommand::AddCellColliders {
            grid: (0, 0),
            batch: cell.colliders,
            baked: Some(cell.baked_colliders),
        });
        sim.apply(SimCommand::SetPhysicsCenter {
            grid: (0, 0),
            radius: 1,
        });
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![AnimatedObjectEvent::Added(animated)]);
        for command in objects.take_kinematic_releases() {
            sim.apply(command);
        }
        Self { sim, objects }
    }

    /// One render frame as the game runs it: the playing clips advance, the kinematic bodies are
    /// aimed at their poses, the sim ticks one fixed step.
    pub(super) fn frame(&mut self) {
        self.objects.tick(FIXED_DT);
        let poses = self.objects.kinematic_poses();
        if !poses.is_empty() {
            self.sim.set_kinematic_poses(poses);
        }
        self.sim.tick(FIXED_DT);
    }

    /// The kinematic poses the last frame aimed the bodies at.
    pub(super) fn poses(&self) -> &[KinematicPose] {
        self.objects.kinematic_poses()
    }

    pub(super) fn feet(&self) -> Vec3 {
        let centre = self.sim.player_debug().pos;
        bethesda_space::position_from_engine(centre - Vec3::Y * CENTER_ABOVE_FEET)
    }

    /// The height of the first surface straight below `above`, whatever kinematic body or static
    /// collider it belongs to; the player is passed through.
    pub(super) fn surface_below(&self, above: Vec3) -> Option<f32> {
        let origin = bethesda_space::position_to_engine(above.x, above.y, above.z);
        let distance = self
            .sim
            .static_ray_distance(origin, Vec3::NEG_Y, PROBE_REACH)?;
        Some(bethesda_space::position_from_engine(origin - Vec3::Y * distance).z)
    }

    /// Runs frames until some surface lies below `above`; false when none does within
    /// `MAX_COLLIDER_TICKS`.
    pub(super) fn waits_for_surface_below(&mut self, above: Vec3) -> bool {
        for _ in 0..MAX_COLLIDER_TICKS {
            self.frame();
            if self.surface_below(above).is_some() {
                return true;
            }
        }
        false
    }

    /// Ticks until the player stands and moves no further than contact jitter between two steps;
    /// false when it does not within `max_ticks`.
    pub(super) fn comes_to_rest(&mut self, max_ticks: u32) -> bool {
        let mut previous = self.feet();
        for _ in 0..max_ticks {
            self.frame();
            let feet = self.feet();
            if self.sim.player_debug().grounded && feet.distance(previous) <= REST_JITTER {
                return true;
            }
            previous = feet;
        }
        false
    }

    /// Plays the clip `name` of `entity` frame by frame until it ends, calling `after_frame` with
    /// the frame count after each one; returns the clip and the frames it took. Panics when it\n    /// still plays one frame past its length.
    pub(super) fn plays_to_end(
        &mut self,
        entity: EntityId,
        name: &str,
        mut after_frame: impl FnMut(&Self, u32),
    ) -> (PlayedClip, u32) {
        let clip = self
            .objects
            .play_named(entity, name)
            .unwrap_or_else(|error| panic!("{error}"));
        let frame_limit = (clip.length / FIXED_DT).ceil() as u32 + 1;
        let mut frames = 0;
        while self.objects.is_playing(entity) {
            assert!(
                frames < frame_limit,
                "{name} of {} s still plays after {frames} frames",
                clip.length
            );
            self.frame();
            frames += 1;
            after_frame(self, frames);
        }
        (clip, frames)
    }
}
