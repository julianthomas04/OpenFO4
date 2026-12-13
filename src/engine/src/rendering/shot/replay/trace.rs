//! The per-frame trace a replay writes next to each recorded frame. Any part of the renderer can
//! contribute columns: define a [`TraceColumns`] next to the state it reads and add it to
//! [`CONTRIBUTIONS`].

use glam::{Quat, Vec3};

use super::Replay;
use crate::rendering::State;
use crate::rendering::shot::Progress;

/// A group of columns and the reader that fills them for one frame, in the order of `names`.
pub struct TraceColumns<S = State> {
    pub names: &'static [&'static str],
    pub read: fn(&S, &mut TraceRow),
}

/// Every column group, in column order.
pub const CONTRIBUTIONS: &[TraceColumns] = &[FRAME, CAMERA, PLAYER];

/// The values of one frame, as CSV fields.
#[derive(Debug, Default)]
pub struct TraceRow {
    values: Vec<String>,
}

impl TraceRow {
    pub fn number(&mut self, value: f32) {
        self.values.push(format!("{value:.6}"));
    }

    pub fn vec3(&mut self, value: Vec3) {
        for component in value.to_array() {
            self.number(component);
        }
    }

    pub fn quat(&mut self, value: Quat) {
        for component in value.to_array() {
            self.number(component);
        }
    }

    pub fn optional_number(&mut self, value: Option<f32>) {
        match value {
            Some(value) => self.number(value),
            None => self.missing(),
        }
    }

    pub fn text(&mut self, value: impl Into<String>) {
        self.values.push(value.into());
    }

    /// A value the frame does not have, such as the eye before the player is placed.
    pub fn missing(&mut self) {
        self.values.push(String::new());
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the trace columns {names:?} got {got} values")]
pub struct TraceShapeError {
    pub names: &'static [&'static str],
    pub got: usize,
}

pub fn header() -> Vec<&'static str> {
    CONTRIBUTIONS
        .iter()
        .flat_map(|group| group.names.iter().copied())
        .collect()
}

/// Reads every column of this frame; a group that fills a different number of values than it
/// names is an error, since its columns would shift every column after it.
pub fn read_row(state: &State) -> Result<Vec<String>, TraceShapeError> {
    read_groups(CONTRIBUTIONS, state)
}

fn read_groups<S>(groups: &[TraceColumns<S>], source: &S) -> Result<Vec<String>, TraceShapeError> {
    let mut row = TraceRow::default();
    for group in groups {
        let before = row.values.len();
        (group.read)(source, &mut row);
        let got = row.values.len() - before;
        if got != group.names.len() {
            return Err(TraceShapeError {
                names: group.names,
                got,
            });
        }
    }
    Ok(row.values)
}

fn running_replay(state: &State) -> Option<&Replay> {
    match &state.shot.as_ref()?.progress {
        Progress::Replaying(replay) => Some(replay),
        _ => None,
    }
}

/// The frame's time step, the fixed sim steps it ran and how far its input turned the view
/// (degrees, right and up).
const FRAME: TraceColumns = TraceColumns {
    names: &["dt_s", "sim_steps", "look_right_deg", "look_up_deg"],
    read: |state, row| match running_replay(state) {
        Some(replay) => {
            row.text(format!("{:.6}", replay.frame_dt_s));
            row.text(state.sim.stats().steps_last_tick.to_string());
            row.number(replay.look_delta_deg.0);
            row.number(replay.look_delta_deg.1);
        }
        None => (0..4).for_each(|_| row.missing()),
    },
};

/// The camera as rendered: engine-space eye, look angles in degrees (pitch positive up) and the
/// vertical field of view of the projection with the horizontal one it gives at this aspect.
const CAMERA: TraceColumns = TraceColumns {
    names: &[
        "camera_x",
        "camera_y",
        "camera_z",
        "yaw_deg",
        "pitch_deg",
        "fov_y_deg",
        "fov_x_deg",
    ],
    read: |state, row| {
        row.vec3(state.camera.eye);
        row.number(state.camera_controller.yaw().to_degrees());
        row.number(state.camera_controller.pitch().to_degrees());
        row.number(state.camera.fovy);
        let half_y = (state.camera.fovy.to_radians() / 2.0).tan();
        row.number((2.0 * (half_y * state.camera.aspect).atan()).to_degrees());
    },
};

/// The player body's engine-space velocity.
const PLAYER: TraceColumns = TraceColumns {
    names: &["velocity_x", "velocity_y", "velocity_z"],
    read: |state, row| row.vec3(state.sim.player_velocity()),
};

#[cfg(test)]
mod tests {
    use super::*;

    const POSITION: TraceColumns<Vec3> = TraceColumns {
        names: &["x", "y", "z"],
        read: |position, row| row.vec3(*position),
    };
    const LABEL: TraceColumns<Vec3> = TraceColumns {
        names: &["label"],
        read: |_, row| row.text("Root/Idle"),
    };
    const SHORT: TraceColumns<Vec3> = TraceColumns {
        names: &["a", "b"],
        read: |_, row| row.missing(),
    };

    #[test]
    fn groups_fill_their_columns_in_order() {
        let row = read_groups(&[POSITION, LABEL], &Vec3::new(1.0, -2.5, 0.0)).unwrap();
        assert_eq!(row, ["1.000000", "-2.500000", "0.000000", "Root/Idle"]);
    }

    #[test]
    fn a_group_that_fills_fewer_values_than_it_names_is_an_error() {
        assert_eq!(
            read_groups(&[LABEL, SHORT, POSITION], &Vec3::ZERO),
            Err(TraceShapeError {
                names: &["a", "b"],
                got: 1
            })
        );
    }

    #[test]
    fn the_header_names_every_contributed_column_once() {
        let header = header();
        let unique: std::collections::HashSet<_> = header.iter().collect();
        assert_eq!(unique.len(), header.len());
        for column in ["camera_x", "dt_s", "velocity_z"] {
            assert!(header.contains(&column), "{column}");
        }
    }
}
