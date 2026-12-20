use glam::Vec3;

use super::{LOG_TARGET, PLAYER_REF};
use crate::assets::db::placed_pose::PlacedPose;
use crate::bethesda_space::{position_to_engine, yaw_from_rotation_z};
use crate::rendering::State;
use crate::rendering::camera::CameraController;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MoveReference {
    pub(crate) subject: String,
    pub(crate) target: String,
    pub(crate) offset: [f32; 3],
    pub(crate) match_rotation: bool,
}

#[derive(Debug)]
struct Destination {
    position: Vec3,
    yaw: Option<f32>,
}

impl MoveReference {
    fn moves_player(&self) -> bool {
        self.subject.eq_ignore_ascii_case(PLAYER_REF)
    }

    fn destination(&self, pose: PlacedPose) -> anyhow::Result<Destination> {
        let [x, y, z] = std::array::from_fn(|i| pose.position[i] + self.offset[i]);
        let position = position_to_engine(x, y, z);
        anyhow::ensure!(
            position.is_finite(),
            "the destination position is not finite"
        );
        let yaw = self
            .match_rotation
            .then(|| yaw_from_rotation_z(pose.rotation[2]));
        anyhow::ensure!(
            yaw.is_none_or(f32::is_finite),
            "the destination heading is not finite"
        );
        Ok(Destination { position, yaw })
    }
}

fn player_destination(camera: &mut CameraController, destination: &Destination) -> Vec3 {
    if let Some(yaw) = destination.yaw {
        camera.set_look(yaw, camera.pitch());
    }
    destination.position
}

impl State {
    pub(super) fn apply_script_move(&mut self, request: &MoveReference) {
        if !request.moves_player() {
            tracing::warn!(
                target: LOG_TARGET,
                "ObjectReference.MoveTo of {} to {} left it in place: moving references other \
                 than the player is not implemented",
                request.subject,
                request.target,
            );
            return;
        }
        if let Err(error) = self.move_player(request) {
            tracing::warn!(
                target: LOG_TARGET,
                "ObjectReference.MoveTo of the player to {} did not move the player: {error:#}",
                request.target,
            );
        }
    }

    fn move_player(&mut self, request: &MoveReference) -> anyhow::Result<()> {
        let target = self.streamer.script_placement_pose(&request.target)?;
        let destination = request.destination(target)?;
        let pos = player_destination(&mut self.camera_controller, &destination);
        self.teleport_player(pos);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
