//! The per-frame trace a replay writes next to each recorded frame. Any part of the renderer can
//! contribute columns: define a [`TraceColumns`] next to the state it reads and add it to
//! [`CONTRIBUTIONS`].

use glam::{Mat4, Quat, Vec3};

use super::Replay;
use crate::anim::pose::local_to_model;
use crate::rendering::State;
use crate::rendering::shot::Progress;
use crate::sim::SimWorld;

/// A group of columns and the reader that fills them for one frame, in the order of `names`.
pub struct TraceColumns<S = State> {
    pub names: &'static [&'static str],
    pub read: fn(&S, &mut TraceRow),
}

/// Every column group, in column order.
pub const CONTRIBUTIONS: &[TraceColumns] = &[
    FRAME,
    CAMERA,
    PLAYER,
    GRAPH,
    WEAPON,
    crate::rendering::pipboy_camera_trace::PIPBOY_TRACE_COLUMNS,
];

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
        row.number(horizontal_fov_deg(state.camera.fovy, state.camera.aspect));
    },
};

/// The horizontal field of view, degrees, of a vertical one of `fov_y_deg` at `aspect` (width
/// over height).
fn horizontal_fov_deg(fov_y_deg: f32, aspect: f32) -> f32 {
    let half_y = (fov_y_deg.to_radians() / 2.0).tan();
    (2.0 * (half_y * aspect).atan()).to_degrees()
}

/// The player body's engine-space velocity and the dominant active states of its first-person
/// graph from the root down, joined by `/`.
const PLAYER: TraceColumns = TraceColumns {
    names: &[
        "velocity_x",
        "velocity_y",
        "velocity_z",
        "first_person_states",
    ],
    read: |state, row| {
        row.vec3(state.sim.player_velocity());
        match state.sim.player_active_states() {
            Some(states) => row.text(
                states
                    .iter()
                    .map(|name| &**name)
                    .collect::<Vec<_>>()
                    .join("/"),
            ),
            None => row.missing(),
        }
    },
};

/// Graph variables of the player's first-person graph that drive the turn and pitch sway.
const GRAPH_VARIABLES: [&str; 6] = [
    "TurnDelta",
    "fControllerXRaw",
    "fControllerYRaw",
    "TurnDeltaSmoothedDamped",
    "PitchDeltaSmoothedDamped",
    "TurnDeltaDamped",
];

/// The [`GRAPH_VARIABLES`] after the last animation step, empty where the graph has none.
const GRAPH: TraceColumns = TraceColumns {
    names: &GRAPH_VARIABLES,
    read: |state, row| {
        for name in GRAPH_VARIABLES {
            row.optional_number(state.sim.player_graph_variable(name));
        }
    },
};

const CAMERA_JOINT: &str = "Camera";
const WEAPON_JOINT: &str = "WEAPON";

/// The WEAPON joint of the drawn first-person pose relative to the Camera joint, in model space
/// (the view turns and pitches the whole model about the Camera joint): offset in engine units and
/// rotation as a quaternion x, y, z, w. The same measure the first-person motion tests record.
const WEAPON: TraceColumns = TraceColumns {
    names: &[
        "weapon_x",
        "weapon_y",
        "weapon_z",
        "weapon_qx",
        "weapon_qy",
        "weapon_qz",
        "weapon_qw",
    ],
    read: |state, row| match weapon_from_camera(&state.sim) {
        Some((offset, rotation)) => {
            row.vec3(offset);
            row.quat(rotation);
        }
        None => (0..7).for_each(|_| row.missing()),
    },
};

fn weapon_from_camera(sim: &SimWorld) -> Option<(Vec3, Quat)> {
    let skeleton = sim.player_skeleton()?;
    let camera = usize::from(skeleton.index_of(CAMERA_JOINT)?);
    let weapon = usize::from(skeleton.index_of(WEAPON_JOINT)?);
    let mut local = Vec::new();
    let local = sim.player_pose(&mut local)?;
    let mut model = vec![Mat4::IDENTITY; skeleton.len()];
    if let Err(error) = local_to_model(skeleton, local, &mut model) {
        tracing::warn!("replay trace: the player's pose does not fit its skeleton: {error}");
        return None;
    }
    let (_, rotation, position) = model[weapon].to_scale_rotation_translation();
    Some((position - model[camera].w_axis.truncate(), rotation))
}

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
    fn a_group_that_fills_more_values_than_it_names_is_an_error() {
        const LONG: TraceColumns<Vec3> = TraceColumns {
            names: &["only"],
            read: |position, row| row.vec3(*position),
        };
        assert_eq!(
            read_groups(&[LONG], &Vec3::ZERO),
            Err(TraceShapeError {
                names: &["only"],
                got: 3
            })
        );
    }

    #[test]
    fn the_horizontal_field_of_view_follows_the_aspect() {
        assert!((horizontal_fov_deg(75.0, 1.0) - 75.0).abs() < 1e-3);
        let narrow = 1.0 / 3.0_f32.sqrt();
        assert!((horizontal_fov_deg(90.0, narrow) - 60.0).abs() < 1e-3);
        assert!(horizontal_fov_deg(60.0, 16.0 / 9.0) > 90.0);
    }

    #[test]
    fn missing_and_optional_values_leave_an_empty_field() {
        let mut row = TraceRow::default();
        row.optional_number(Some(2.0));
        row.optional_number(None);
        row.missing();
        row.quat(Quat::IDENTITY);
        assert_eq!(
            row.values,
            [
                "2.000000", "", "", "0.000000", "0.000000", "0.000000", "1.000000"
            ]
        );
    }

    #[test]
    fn the_header_names_every_contributed_column_once() {
        let header = header();
        let unique: std::collections::HashSet<_> = header.iter().collect();
        assert_eq!(unique.len(), header.len());
        for column in [
            "camera_x",
            "dt_s",
            "velocity_z",
            "first_person_states",
            "TurnDelta",
            "weapon_qw",
            "pipboy_open",
        ] {
            assert!(header.contains(&column), "{column}");
        }
    }

    #[test]
    fn the_header_keeps_the_replay_columns_ahead_of_the_animation_ones() {
        let header = header();
        let at = |name: &str| header.iter().position(|column| *column == name).unwrap();
        let order = [
            "dt_s",
            "camera_x",
            "velocity_x",
            "velocity_z",
            "first_person_states",
            "TurnDelta",
            "weapon_x",
            "pipboy_open",
        ];
        let positions: Vec<_> = order.iter().map(|name| at(name)).collect();
        assert!(positions.is_sorted(), "{order:?} at {positions:?}");
        assert_eq!(at("first_person_states"), at("velocity_z") + 1);
    }
}
