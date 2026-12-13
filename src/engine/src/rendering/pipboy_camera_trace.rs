//! What the Pip-Boy does to the view: one log line per presence change, and the same reading for
//! any frame through [`State::pipboy_camera_trace`], which the replay trace writes per frame
//! ([`PIPBOY_TRACE_COLUMNS`]).

use std::fmt;
use std::sync::Arc;

use glam::Vec3;

use super::State;
use super::first_person::body::FollowedView;
use super::shot::replay::{TraceColumns, TraceRow};
use crate::anim::behavior::ActiveClip;
use crate::sim::pipboy::PipBoyPresence;

/// The view as the Pip-Boy left it in the last frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WristCamera {
    pub presence: PipBoyPresence,
    pub followed: Option<FollowedView>,
    pub world_vertical_fov_degrees: f32,
    pub viewmodel_vertical_fov_degrees: f32,
    /// The window pixels the wrist screen's glass covers.
    pub glass: Option<egui::Rect>,
}

/// One frame of the Pip-Boy's view.
#[derive(Clone, Debug, PartialEq)]
pub struct PipBoyCameraTrace {
    pub open: bool,
    pub presence: PipBoyPresence,
    /// The dominant active states of the player's graph, from the root down.
    pub graph_states: Vec<Arc<str>>,
    pub clips: Vec<ActiveClip>,
    /// The followed `Camera` bone's eye minus the player's eye, engine units; `None` while the
    /// view does not follow it.
    pub camera_offset: Option<Vec3>,
    /// The view's pitch in degrees, positive up.
    pub view_pitch_degrees: f32,
    /// The `Camera Control` channel; `None` while the view does not follow the arm.
    pub camera_control: Option<f32>,
    pub world_vertical_fov_degrees: f32,
    pub viewmodel_vertical_fov_degrees: f32,
    /// The window pixels the wrist screen's glass covers.
    pub glass: Option<egui::Rect>,
}

impl fmt::Display for PipBoyCameraTrace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "open {} presence {:?} view pitch {:+.2} deg, vertical FOV world {:.2} viewmodel {:.2} deg",
            self.open,
            self.presence,
            self.view_pitch_degrees,
            self.world_vertical_fov_degrees,
            self.viewmodel_vertical_fov_degrees,
        )?;
        match (self.camera_offset, self.camera_control) {
            (Some(offset), Some(control)) => write!(
                f,
                ", Camera bone {:+.3} {:+.3} {:+.3} from the eye, Camera Control {control:+.3}",
                offset.x, offset.y, offset.z
            )?,
            _ => write!(f, ", view not on the Camera bone")?,
        }
        match self.glass {
            Some(glass) => write!(
                f,
                ", glass centre ({:.0}, {:.0}) size {:.0}x{:.0} px",
                glass.center().x,
                glass.center().y,
                glass.width(),
                glass.height()
            )?,
            None => write!(f, ", no glass on screen")?,
        }
        let states: Vec<&str> = self.graph_states.iter().map(AsRef::as_ref).collect();
        write!(f, ", graph [{}]", states.join(" > "))?;
        for clip in &self.clips {
            write!(
                f,
                ", clip {} at {:.3} s",
                clip.name.as_deref().unwrap_or("(unnamed)"),
                clip.time
            )?;
        }
        Ok(())
    }
}

impl State {
    /// The Pip-Boy's view in the last frame, for a per-frame capture trace.
    pub fn pipboy_camera_trace(&self) -> PipBoyCameraTrace {
        let camera = &self.wrist_camera;
        let followed = camera.followed;
        PipBoyCameraTrace {
            open: self.sim.pipboy_snapshot().model.open,
            presence: camera.presence,
            graph_states: self
                .sim
                .player_active_states()
                .map_or_else(Vec::new, <[Arc<str>]>::to_vec),
            clips: self.sim.player_active_clip_states(),
            camera_offset: followed
                .zip(self.sim.player_eye())
                .map(|(view, eye)| view.pose.eye - eye),
            view_pitch_degrees: self.camera.forward().y.clamp(-1.0, 1.0).asin().to_degrees(),
            camera_control: followed.map(|view| view.camera_control),
            world_vertical_fov_degrees: camera.world_vertical_fov_degrees,
            viewmodel_vertical_fov_degrees: camera.viewmodel_vertical_fov_degrees,
            glass: camera.glass,
        }
    }

    /// Keeps this frame's view and logs it when the Pip-Boy's presence changed.
    pub(super) fn record_wrist_camera(&mut self, camera: WristCamera) {
        let previous = std::mem::replace(&mut self.wrist_camera, camera).presence;
        if previous != camera.presence {
            tracing::info!(
                "Pip-Boy {previous:?} -> {:?}: {}",
                camera.presence,
                self.pipboy_camera_trace()
            );
        }
    }
}

/// The Pip-Boy's view per replayed frame: whether it is open and where the arm is, the active
/// clips as `name@seconds` joined by `;`, the followed Camera bone from the eye (engine units),
/// the Camera Control channel, the rendered view's pitch (degrees, positive up), the viewmodel's
/// vertical field of view and the glass's centre and size in window pixels.
pub const PIPBOY_TRACE_COLUMNS: TraceColumns = TraceColumns {
    names: &[
        "pipboy_open",
        "pipboy_presence",
        "pipboy_clips",
        "camera_bone_dx",
        "camera_bone_dy",
        "camera_bone_dz",
        "camera_control",
        "view_pitch_deg",
        "viewmodel_fov_y_deg",
        "glass_cx",
        "glass_cy",
        "glass_w",
        "glass_h",
    ],
    read: |state, row| write_trace(&state.pipboy_camera_trace(), row),
};

fn write_trace(trace: &PipBoyCameraTrace, row: &mut TraceRow) {
    row.text(u8::from(trace.open).to_string());
    row.text(format!("{:?}", trace.presence));
    row.text(
        trace
            .clips
            .iter()
            .map(|clip| {
                format!(
                    "{}@{:.3}",
                    clip.name.as_deref().unwrap_or("(unnamed)"),
                    clip.time
                )
            })
            .collect::<Vec<_>>()
            .join(";"),
    );
    match trace.camera_offset {
        Some(offset) => row.vec3(offset),
        None => (0..3).for_each(|_| row.missing()),
    }
    row.optional_number(trace.camera_control);
    row.number(trace.view_pitch_degrees);
    row.number(trace.viewmodel_vertical_fov_degrees);
    match trace.glass {
        Some(glass) => {
            row.number(glass.center().x);
            row.number(glass.center().y);
            row.number(glass.width());
            row.number(glass.height());
        }
        None => (0..4).for_each(|_| row.missing()),
    }
}
