//! The root motion of the player's furniture clips against a converted installation: every clip of
//! the first-person furniture pack carries the displacement the seated player makes while it plays
//! as a table, and the real player path must move the body by it. The tests cover the clips the
//! quest's route plays: the cryo pod's exit, the Pip-Boy pickup and the vault console. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_furniture_root_motion -- --ignored --nocapture`.

use std::f32::consts::PI;

use glam::{Vec2, Vec3};
use serde_json::Value;

use super::real_install_furniture_activate::{PIPBOY_PICKUP, VAULT_CONSOLE};
use super::real_install_furniture_slot::{
    CONSOLE_FURNITURE, PICKUP_FURNITURE, POD_FURNITURE, keywords_of,
};
use super::real_install_self_animation::{Install, animated_player};
use crate::anim::actor::EXIT_REQUEST_EVENT;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::audio::test_support::SharedBuffer;
use crate::bethesda_space::{
    UNITS_FROM_ENGINE, axes_from_engine, position_from_engine, yaw_from_rotation_z,
};
use crate::sim::test_world::{SPAWN_AT, hold, spawned_at};
use crate::sim::{FIXED_DT, PlayerInput, SimCommand, SimWorld, look_direction};

const CLIP_PACK: &str = "meshes/Actors/Character/_1stPerson/CharacterAssets/Furniture.anims.glb";
const LENGTH_TOLERANCE_SECONDS: f32 = 0.01;
/// The spacing of the clip times at which the tests print the body next to the table.
const SAMPLE_EVERY_SECONDS: f32 = 1.0;
const SETTLE_SECONDS: f32 = 1.0;
/// How long the player sits before asking to leave; the route waited about three seconds.
const SEATED_SECONDS: f32 = 1.0;
const START_SECONDS: f32 = 10.0;
/// How much of a clip's end is left out of a full-clip check, so that the check stops while the
/// clip still plays.
const CLIP_END_MARGIN_SECONDS: f32 = 0.1;

/// The span of the pod exit clip in which the table asks for the door-opening drift and the walk
/// that follows it, before the lateral part of the table grows; the samples the test prints show
/// both parts.
const DRIFT_SPAN_SECONDS: f32 = 8.0;
/// The backward distance at which the heading test reads the body: a hundred times the tolerance,
/// so a body that does not move is far from it.
const HEADING_SAMPLE_GAME_UNITS: f32 = 5.0;

/// An f32 position near the spawn is spaced far finer than this and the rounding of the summed
/// table steps adds far less, so a body that follows the table is within this of it; the pod's
/// table asks for far more than this early in the span, which the printed samples show.
pub(crate) const POSITION_TOLERANCE_GAME_UNITS: f32 = 0.05;
/// A table whose every value is below this asks for no motion at all; the Pip-Boy pickup's table
/// is meant to be one, as `the_pickup_clip_asks_for_no_motion_and_the_body_stays_while_it_plays`
/// asserts.
const ZERO_TABLE_GAME_UNITS: f32 = 0.001;
/// Pins of the pod exit table read from the converted clip: its row count and its value at a
/// sample time.
const POD_TABLE_ROWS: usize = 681;
const POD_TABLE_PIN_SECONDS: f32 = 5.333;
const POD_TABLE_PIN_BACKWARD_GAME_UNITS: f32 = 7.943;
const TABLE_PIN_TOLERANCE_GAME_UNITS: f32 = 0.01;

/// A furniture clip of the quest's route and how the route gets it played.
struct RouteClip {
    furniture: &'static str,
    clip: &'static str,
    /// The name the player's graph reports for its generator of the clip, where several generators
    /// of the graph carry names that contain it; the length tells the clip apart in any case.
    generator: Option<&'static str>,
    /// Whether the player has to ask to leave before the clip plays; the single-animation
    /// furniture plays its clip on entering.
    asks_to_leave: bool,
}

/// The pod exit clip of the converted furniture pack.
pub(crate) const POD_EXIT_CLIP: &str = "Furniture/CryoPodExit/ExitToStand";

const POD_EXIT: RouteClip = RouteClip {
    furniture: POD_FURNITURE,
    clip: POD_EXIT_CLIP,
    generator: Some("ExitToStand"),
    asks_to_leave: true,
};
const PIPBOY_PICKUP_CLIP: RouteClip = RouteClip {
    furniture: PICKUP_FURNITURE,
    clip: PIPBOY_PICKUP.name,
    generator: None,
    asks_to_leave: false,
};
const CONSOLE_CLIP: RouteClip = RouteClip {
    furniture: CONSOLE_FURNITURE,
    clip: VAULT_CONSOLE.name,
    generator: None,
    asks_to_leave: false,
};

/// The extracted root motion of a clip as the installer writes it: one row of (x, up, z, yaw) per
/// step in converted model space, whose unit is a tenth of a game unit and whose z axis points
/// backward (the model faces its -Z axis). A clip without a table has no rows.
pub(crate) struct ReferenceFrame {
    step: f32,
    rows: Vec<[f32; 4]>,
}

impl ReferenceFrame {
    pub(crate) fn of_clip(name: &str) -> Self {
        let root = resolve_asset_root(
            &AssetRootEnv::from_process(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation");
        let pack = root.join(CLIP_PACK);
        let document = gltf::Gltf::open(&pack)
            .unwrap_or_else(|error| panic!("{}: {error}", pack.display()))
            .document;
        let animation = document
            .animations()
            .find(|animation| animation.name() == Some(name))
            .unwrap_or_else(|| panic!("{}: no clip {name}", pack.display()));
        let extras: Value = serde_json::from_str(
            animation
                .extras()
                .as_ref()
                .unwrap_or_else(|| panic!("{name} has no extras"))
                .get(),
        )
        .expect("the clip extras are JSON");
        let frame = &extras["reference_frame"];
        match frame["state"].as_str() {
            Some("none") => {
                return Self {
                    step: 0.0,
                    rows: Vec::new(),
                };
            }
            Some("exported") => {}
            _ => panic!("{name}: no reference frame state the tests know: {frame}"),
        }
        let samples: Vec<f32> = frame["samples"]
            .as_array()
            .expect("samples")
            .iter()
            .map(|sample| sample.as_f64().expect("a number") as f32)
            .collect();
        let (whole_rows, remainder) = samples.as_chunks::<4>();
        assert!(
            remainder.is_empty(),
            "{name}: {} samples are not a whole number of rows",
            samples.len()
        );
        Self {
            step: frame["step"].as_f64().expect("step") as f32,
            rows: whole_rows.to_vec(),
        }
    }

    /// The displacement at `clip_time`, rows interpolated linearly, as (lateral, backward) in
    /// game units; zero for a clip without a table.
    fn at(&self, clip_time: f32) -> Vec2 {
        Vec2::new(self.column_at(clip_time, 0), self.column_at(clip_time, 2))
    }

    /// The lift at `clip_time` in game units; zero for a clip without a table.
    pub(crate) fn up_at(&self, clip_time: f32) -> f32 {
        self.column_at(clip_time, 1)
    }

    /// One column of the table at `clip_time`, rows interpolated linearly, in game units.
    fn column_at(&self, clip_time: f32, column: usize) -> f32 {
        if self.rows.is_empty() {
            return 0.0;
        }
        let position = (clip_time / self.step).clamp(0.0, (self.rows.len() - 1) as f32);
        let below = position.floor() as usize;
        let above = (below + 1).min(self.rows.len() - 1);
        let blend = position - below as f32;
        (self.rows[below][column] * (1.0 - blend) + self.rows[above][column] * blend)
            * UNITS_FROM_ENGINE
    }

    /// The lowest and the highest lift of any row, in game units; `None` for a clip without a
    /// table.
    pub(crate) fn up_range(&self) -> Option<(f32, f32)> {
        self.rows
            .iter()
            .map(|row| row[1] * UNITS_FROM_ENGINE)
            .fold(None, |range, up| match range {
                None => Some((up, up)),
                Some((low, high)) => Some((low.min(up), high.max(up))),
            })
    }

    /// The displacement at `clip_time` as a move in the world, in game units (x east, y north,
    /// z up), of a body whose view looks along `yaw`: lateral to the right of the view, backward
    /// against it, and the lift straight up.
    pub(crate) fn world_displacement_at(&self, clip_time: f32, yaw: f32) -> Vec3 {
        let table = self.at(clip_time);
        let facing = look_direction(yaw, 0.0);
        axes_from_engine(facing.cross(Vec3::Y) * table.x - facing * table.y)
            + Vec3::Z * self.up_at(clip_time)
    }

    /// The clip time of the first row that asks for `game_units` of backward motion.
    fn first_time_backward(&self, game_units: f32) -> Option<f32> {
        self.rows
            .iter()
            .position(|row| row[2] * UNITS_FROM_ENGINE >= game_units)
            .map(|index| index as f32 * self.step)
    }

    /// The largest absolute value of any column, scaled to game units.
    fn largest_value(&self) -> f32 {
        let rows = self.rows.iter().flatten();
        rows.map(|value| value.abs() * UNITS_FROM_ENGINE)
            .fold(0.0, f32::max)
    }
}

/// How the body followed the table over a stretch of clip time.
struct Following {
    /// The first tick off the table by more than the tolerance: (clip time, moved, table).
    first_miss: Option<(f32, Vec2, Vec2)>,
    /// One tick per `SAMPLE_EVERY_SECONDS` of clip time: (clip time, moved, table).
    samples: Vec<(f32, Vec2, Vec2)>,
    /// The largest distance of the body from the table on any one axis over the stretch.
    largest_miss: f32,
    /// The first tick at or after the clip time the caller asked to probe, with the body's
    /// displacement in the game's axes (x east, y north) beside it.
    probe: Option<Probe>,
}

/// The body at a probed clip time.
struct Probe {
    clip_time: f32,
    moved: Vec2,
    asked: Vec2,
    moved_in_game_axes: Vec2,
}

impl Following {
    /// Prints the body next to the table, so a passing run shows how close they were.
    fn print(&self, what: &str) {
        println!(
            "{what}: largest distance of the body from the table {:.4} game units; \
             (clip time s: moved, table) as (lateral, backward) game units:",
            self.largest_miss
        );
        for (clip_time, moved, asked) in &self.samples {
            println!("  {clip_time:.3}: moved {moved:.3}, table {asked:.3}");
        }
        if let Some(probe) = &self.probe {
            println!(
                "  probe at clip time {:.3}: moved {:.3}, table {:.3}; the body's displacement \
                 in game axes (x, y) {:.3}",
                probe.clip_time, probe.moved, probe.asked, probe.moved_in_game_axes
            );
        }
    }
}

/// A spawned player with the real animation, settled, facing `yaw`, who has sat in the route's
/// furniture.
struct Visit {
    sim: SimWorld,
    route: &'static RouteClip,
    clip_length: f32,
    start: Vec3,
    facing: Vec3,
    right: Vec3,
}

impl Visit {
    fn begin(install: &Install, route: &'static RouteClip, yaw: f32) -> Self {
        let clip_length = install
            .clip(route.clip)
            .unwrap_or_else(|error| panic!("{}: {error}", route.clip))
            .duration();
        let mut sim = spawned_at(animated_player(install), SPAWN_AT);
        hold(
            &mut sim,
            PlayerInput {
                yaw,
                ..PlayerInput::default()
            },
        );
        for _ in 0..(SETTLE_SECONDS / FIXED_DT) as usize {
            sim.tick(FIXED_DT);
        }
        let start = sim.player_capsule().expect("a placed player").center;
        sim.apply(SimCommand::SitInFurniture {
            reference: route.furniture.to_owned(),
        });
        sim.begin_furniture_animation(&keywords_of(install, route.furniture));
        let facing = look_direction(yaw, 0.0);
        Self {
            sim,
            route,
            clip_length,
            start,
            facing,
            right: facing.cross(Vec3::Y),
        }
    }

    /// The local time of the route's clip while it plays: the generator is the one that is meant
    /// (where the route names it) and its length, time played plus time left, is the clip's.
    fn clip_time(&self) -> Option<f32> {
        self.sim
            .player_active_clip_states()
            .iter()
            .find(|clip| {
                self.route
                    .generator
                    .is_none_or(|name| clip.name.as_deref() == Some(name))
                    && clip.single_play_left.is_some_and(|left| {
                        (clip.time + left - self.clip_length).abs() <= LENGTH_TOLERANCE_SECONDS
                    })
            })
            .map(|clip| clip.time)
    }

    /// The player's request to leave, as the script link's host sends it when the seated player
    /// activates the furniture again.
    fn ask_to_leave(&mut self) {
        self.sim.send_furniture_event(EXIT_REQUEST_EVENT);
        self.sim.apply(SimCommand::BeginFurnitureExit);
    }

    /// Ticks until the route's clip plays; the time the player's graph takes to start it is not
    /// what these tests measure.
    fn wait_for_the_clip(&mut self) {
        if self.route.asks_to_leave {
            for _ in 0..(SEATED_SECONDS / FIXED_DT) as usize {
                self.sim.tick(FIXED_DT);
            }
            self.ask_to_leave();
        }
        for _ in 0..(START_SECONDS / FIXED_DT) as usize {
            self.sim.tick(FIXED_DT);
            if self.clip_time().is_some() {
                return;
            }
        }
        panic!(
            "the furniture animation plays no clip {} within {START_SECONDS} s: {:?}",
            self.route.clip,
            (
                self.sim.player_furniture_phase(),
                self.sim.player_active_clip_states()
            )
        );
    }

    /// How far the body has moved from where it stood, as (lateral to the right of the view,
    /// backward against it) in game units.
    fn moved(&self) -> Vec2 {
        let delta = (self.sim.player_capsule().expect("a placed player").center - self.start)
            .with_y(0.0)
            * UNITS_FROM_ENGINE;
        Vec2::new(delta.dot(self.right), -delta.dot(self.facing))
    }

    /// How far the body has moved from where it stood, in the game's axes (x east, y north).
    fn moved_in_game_axes(&self) -> Vec2 {
        let delta = self.sim.player_capsule().expect("a placed player").center - self.start;
        position_from_engine(delta).truncate()
    }

    /// Ticks while the clip plays up to clip time `until` and compares the body with `table` at
    /// every tick, the lateral direction by its sign.
    fn follow(&mut self, table: &ReferenceFrame, until: f32) -> Following {
        self.follow_probing(table, until, None)
    }

    /// [`Self::follow`] that also records the body at the first tick at or after clip time
    /// `probe_at`.
    fn follow_probing(
        &mut self,
        table: &ReferenceFrame,
        until: f32,
        probe_at: Option<f32>,
    ) -> Following {
        let mut following = Following {
            first_miss: None,
            samples: Vec::new(),
            largest_miss: 0.0,
            probe: None,
        };
        let mut next_sample_at = 0.0;
        while let Some(clip_time) = self.clip_time() {
            if clip_time > until {
                break;
            }
            let (moved, asked) = (self.moved(), table.at(clip_time));
            let miss = (moved - asked).abs().max_element();
            following.largest_miss = following.largest_miss.max(miss);
            if following.first_miss.is_none() && miss > POSITION_TOLERANCE_GAME_UNITS {
                following.first_miss = Some((clip_time, moved, asked));
            }
            if following.probe.is_none() && probe_at.is_some_and(|at| clip_time >= at) {
                following.probe = Some(Probe {
                    clip_time,
                    moved,
                    asked,
                    moved_in_game_axes: self.moved_in_game_axes(),
                });
            }
            if clip_time >= next_sample_at {
                following.samples.push((clip_time, moved, asked));
                next_sample_at += SAMPLE_EVERY_SECONDS;
            }
            self.sim.tick(FIXED_DT);
        }
        following
    }

    fn assert_follows(&mut self, table: &ReferenceFrame, until: f32) {
        let following = self.follow(table, until);
        assert!(
            following.first_miss.is_none(),
            "{}: the body is off the table by more than {POSITION_TOLERANCE_GAME_UNITS} game \
             units. First tick (clip time, moved, table), each (lateral, backward) in game \
             units: {:?}. Samples every {SAMPLE_EVERY_SECONDS} s of clip time: {:?}",
            self.route.clip,
            following.first_miss,
            following.samples
        );
        assert!(
            self.clip_time().is_some_and(|time| time >= until),
            "{}: the clip ended before {until} s",
            self.route.clip
        );
        following.print(self.route.clip);
    }
}

#[test]
fn a_tables_displacement_goes_right_of_the_view_backward_against_it_and_up_in_game_axes() {
    let table = ReferenceFrame {
        step: 1.0,
        rows: vec![[0.0; 4], [10.0, 5.0, 20.0, 0.0]],
    };
    let lateral = 10.0 * UNITS_FROM_ENGINE;
    let lift = 5.0 * UNITS_FROM_ENGINE;
    let backward = 20.0 * UNITS_FROM_ENGINE;

    let facing_east = table.world_displacement_at(1.0, 0.0);
    let turned = table.world_displacement_at(1.0, 0.7);

    assert!(
        facing_east.abs_diff_eq(Vec3::new(-backward, -lateral, lift), 1e-3),
        "{facing_east}"
    );
    assert!(
        (turned.truncate().length() - lateral.hypot(backward)).abs() < 1e-3,
        "{turned}"
    );
    assert!((turned.z - lift).abs() < 1e-3, "{turned}");
    assert_eq!(table.up_range(), Some((0.0, lift)));
}

#[test]
fn a_clip_without_a_table_neither_lifts_nor_has_a_lift_range() {
    let table = ReferenceFrame {
        step: 0.0,
        rows: Vec::new(),
    };

    assert_eq!(table.up_at(1.0), 0.0);
    assert_eq!(table.up_range(), None);
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_pod_exit_clip_table_is_the_one_the_tests_expect() {
    let table = ReferenceFrame::of_clip(POD_EXIT.clip);

    assert_eq!(table.rows.len(), POD_TABLE_ROWS);
    let backward = table.at(POD_TABLE_PIN_SECONDS).y;
    assert!(
        (backward - POD_TABLE_PIN_BACKWARD_GAME_UNITS).abs() <= TABLE_PIN_TOLERANCE_GAME_UNITS,
        "the table asks {backward} game units backward at {POD_TABLE_PIN_SECONDS} s"
    );
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn a_seated_player_follows_the_pod_exit_clip_table_while_the_door_opens_and_after() {
    let install = Install::open();
    let table = ReferenceFrame::of_clip(POD_EXIT.clip);
    let mut visit = Visit::begin(&install, &POD_EXIT, 0.7);
    visit.wait_for_the_clip();

    visit.assert_follows(&table, DRIFT_SPAN_SECONDS);
}

/// Pins that the table's backward is against the view direction at any view yaw. The sign is the
/// one measured in the original (a position read at the pod after its exit clip: at heading 180
/// the displacement is world +y); none of the four yaws here is heading 180, the end-of-clip test
/// runs at that heading and asserts the measured sign.
#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_body_backs_away_from_where_the_view_faces_whatever_the_view_yaw() {
    let install = Install::open();
    let table = ReferenceFrame::of_clip(POD_EXIT.clip);
    let sample_at = table
        .first_time_backward(HEADING_SAMPLE_GAME_UNITS)
        .expect("the table asks for the sample distance");

    let mut misses = Vec::new();
    for yaw in [0.0_f32, 0.7, -2.0, 3.0] {
        let mut visit = Visit::begin(&install, &POD_EXIT, yaw);
        visit.wait_for_the_clip();
        while visit.clip_time().is_some_and(|time| time < sample_at) {
            visit.sim.tick(FIXED_DT);
        }

        let clip_time = visit.clip_time().expect("the clip still plays");
        let (moved, asked) = (visit.moved(), table.at(clip_time));
        println!(
            "yaw {yaw}: facing {:.3}; at clip time {clip_time:.3} s the body moved {moved:.3} \
             and the table asks {asked:.3} as (lateral, backward) game units",
            visit.facing
        );
        if (moved - asked).abs().max_element() > POSITION_TOLERANCE_GAME_UNITS {
            misses.push((yaw, visit.facing, clip_time, moved, asked));
        }
    }

    assert!(
        misses.is_empty(),
        "at the first clip time asking {HEADING_SAMPLE_GAME_UNITS} game units backward, the body \
         must have moved as the table asks, (lateral, backward) against the view direction; per \
         (yaw, facing, clip time, moved, table): {misses:?}"
    );
}

/// The pod exit played out at heading 180, the heading the marker of the route's pod faces (a
/// half turn about Z), in engine view yaw.
fn pod_heading_yaw() -> f32 {
    yaw_from_rotation_z(-PI)
}

/// The clip time at which the original's player position was read at the pod, as a sample time; a
/// measurement of the original that this repository cannot reproduce.
const ORIGINAL_POD_READ_CLIP_SECONDS: f32 = 17.238;
/// How long the test watches the body after the clip has played out.
const AFTER_THE_CLIP_SECONDS: f32 = 1.0;

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_body_ends_the_pod_exit_clip_where_its_whole_table_puts_it_and_stays_there() {
    let install = Install::open();
    let table = ReferenceFrame::of_clip(POD_EXIT.clip);
    let log = SharedBuffer::default();
    let guard = log.capture("warn");
    let mut visit = Visit::begin(&install, &POD_EXIT, pod_heading_yaw());
    visit.wait_for_the_clip();

    let until = visit.clip_length + AFTER_THE_CLIP_SECONDS;
    let following = visit.follow_probing(&table, until, Some(ORIGINAL_POD_READ_CLIP_SECONDS));
    following.print(POD_EXIT.clip);

    assert!(
        following.first_miss.is_none(),
        "{}: the body is off the table by more than {POSITION_TOLERANCE_GAME_UNITS} game units. \
         First tick (clip time, moved, table): {:?}. Samples: {:?}",
        POD_EXIT.clip,
        following.first_miss,
        following.samples
    );
    let probe = following
        .probe
        .as_ref()
        .expect("the clip reached the time of the original's read");
    assert!(
        probe.moved_in_game_axes.y > 0.0,
        "at heading 180 the original's displacement is world +y; at clip time {} the body's \
         displacement in game axes (x, y) is {}",
        probe.clip_time,
        probe.moved_in_game_axes
    );
    assert!(
        visit.clip_time().is_none(),
        "the clip still plays {AFTER_THE_CLIP_SECONDS} s after its end"
    );
    let table_end = table.at(visit.clip_length);
    let (at_the_end, ticks) = (visit.moved(), (AFTER_THE_CLIP_SECONDS / FIXED_DT) as usize);
    println!(
        "{}: after the clip the body is at {at_the_end:.3}, the table's last row is {table_end:.3}",
        POD_EXIT.clip
    );
    assert!(
        (at_the_end - table_end).abs().max_element() <= POSITION_TOLERANCE_GAME_UNITS,
        "{}: the body ends at {at_the_end} (lateral, backward), the table at {table_end}",
        POD_EXIT.clip
    );
    for _ in 0..ticks {
        visit.sim.tick(FIXED_DT);
    }
    let later = visit.moved();
    println!(
        "{}: {AFTER_THE_CLIP_SECONDS} s later the body is at {later:.3}",
        POD_EXIT.clip
    );
    assert!(
        (later - at_the_end).abs().max_element() <= POSITION_TOLERANCE_GAME_UNITS,
        "{}: the body moved from {at_the_end} to {later} after the clip had ended",
        POD_EXIT.clip
    );
    drop(guard);
    let warnings = log.drain();
    let about_the_clip: Vec<&str> = warnings
        .lines()
        .filter(|line| line.contains("root motion") || line.contains(PATH_GAP_WARNING))
        .collect();
    println!("warnings about the clip's motion over the pod exit: {about_the_clip:?}");
    assert!(
        !warnings.contains(PATH_GAP_WARNING),
        "a body that followed the table was reported as kept from it: {warnings}"
    );
}

/// What the warning about a body kept from the clip's path says, whatever the gap.
const PATH_GAP_WARNING: &str = "game units short of where the clip";
/// The turret's enter clip, the one clip of the pack whose table lifts the body, and the height
/// its last row lifts it to, read from the converted clip.
const TURRET_ENTER_CLIP: &str = "Furniture/VertibirdMinigunTurret/EnterFromStand";
const TURRET_LIFT_GAME_UNITS: f32 = 125.017;

#[test]
#[ignore = "needs the converted first-person clips in the install"]
fn the_turret_enter_clip_table_lifts_the_body_and_never_lowers_it_again() {
    let table = ReferenceFrame::of_clip(TURRET_ENTER_CLIP);

    let lifts: Vec<f32> = table
        .rows
        .iter()
        .map(|row| row[1] * UNITS_FROM_ENGINE)
        .collect();
    let (lowest, highest) = lifts
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), &lift| {
            (low.min(lift), high.max(lift))
        });
    let last = *lifts.last().expect("a table with rows");
    println!(
        "{TURRET_ENTER_CLIP}: {} rows, lift {lowest:.3} to {highest:.3} game units, last row {last:.3}",
        lifts.len()
    );

    assert!(
        (last - TURRET_LIFT_GAME_UNITS).abs() <= TABLE_PIN_TOLERANCE_GAME_UNITS,
        "the last row lifts to {last}, expected {TURRET_LIFT_GAME_UNITS}"
    );
    assert!(
        lowest >= -TABLE_PIN_TOLERANCE_GAME_UNITS
            && highest <= last + TABLE_PIN_TOLERANCE_GAME_UNITS,
        "the lift is not a rise that holds: {lowest} to {highest}, ending at {last}"
    );
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_pickup_clip_asks_for_no_motion_and_the_body_stays_while_it_plays() {
    let install = Install::open();
    let table = ReferenceFrame::of_clip(PIPBOY_PICKUP_CLIP.clip);
    assert!(
        !table.rows.is_empty() && table.largest_value() < ZERO_TABLE_GAME_UNITS,
        "the pickup's table is meant to ask for no motion: {} rows, largest value {}",
        table.rows.len(),
        table.largest_value()
    );

    let mut visit = Visit::begin(&install, &PIPBOY_PICKUP_CLIP, 0.7);
    visit.wait_for_the_clip();
    let until = visit.clip_length - CLIP_END_MARGIN_SECONDS;
    visit.assert_follows(&table, until);
}

#[test]
#[ignore = "needs the converted first-person graphs and clips in the install"]
fn the_console_clip_has_no_table_and_the_body_stays_while_it_plays() {
    let install = Install::open();
    let table = ReferenceFrame::of_clip(CONSOLE_CLIP.clip);
    assert!(
        table.rows.is_empty(),
        "the console clip is meant to carry no table: {} rows",
        table.rows.len()
    );

    let mut visit = Visit::begin(&install, &CONSOLE_CLIP, 0.7);
    visit.wait_for_the_clip();
    let until = visit.clip_length - CLIP_END_MARGIN_SECONDS;
    visit.assert_follows(&table, until);
}
