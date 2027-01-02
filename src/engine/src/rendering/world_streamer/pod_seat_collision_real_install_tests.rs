//! The player seated in the wake-up pod of the converted `Vault111Cryo` and asked to leave it,
//! with the pod's own collision and clips and the player's real furniture graph in one sim: where
//! the body is from the seat to the leave and after it. The view is fed to the sim every frame as
//! the game does, so the exit clip's table turns onto the seat's heading. Ignored by default
//! (needs an installation).

use std::path::Path;

use glam::Vec3;

use super::moving_cell_harness::{MAX_COLLIDER_TICKS, MovingCell, REST_JITTER, take_animated};
use super::real_install::interior_cell;
use crate::anim::actor::first_person::{GraphSeed, load_first_person_animation};
use crate::anim::real_install_furniture_root_motion::{
    POD_EXIT_CLIP, POSITION_TOLERANCE_GAME_UNITS, ReferenceFrame,
};
use crate::assets::db::test_support::installed_database;
use crate::assets::furniture_catalog::load_furniture_catalog;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::audio::test_support::SharedBuffer;
use crate::bethesda_space::{
    UNITS_FROM_ENGINE, compass_heading_degrees, position_to_engine, relative_bearing_degrees,
};
use crate::papyrus::same_animation_event;
use crate::rendering::animated_objects::GraphReply;
use crate::rendering::camera::CameraController;
use crate::rendering::furniture_seat::{EXIT_REQUEST_EVENT, face_the_seat, seat_from};
use crate::sim::mouse_look::tests::original_settings;
use crate::sim::player_anim::PlayerAnimation;
use crate::sim::{FIXED_DT, PlayerInput, SimCommand, SimWorld, refr_entity_id};

const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
const POD: &str = "04A011:Fallout4.esm";
/// The base `placed_objects` names for the pod.
const POD_BASE: &str = "02522D:Fallout4.esm";
/// Sent to the pod's graph by the test; the spelling is the test's input.
const POD_SEAT_EVENT: &str = "g_idleSitInstant";
const EXIT_CLIP: &str = "ExitToStand";
const POD_EXIT_STOP: &str = "exitStop";
/// Where the view looks before the sit, to see the sit turn it.
const BEFORE_THE_SIT_YAW: f32 = 1.0;
/// The compass reads to 0.1 degree.
const COMPASS_TOLERANCE_DEGREES: f32 = 0.11;
const SEATED_SECONDS: f32 = 5.0;
const AFTER_THE_LEAVE_SECONDS: f32 = 2.0;
/// Engine units: the downward ray that names the surface under the marker starts just above it
/// and reaches far below it.
const RAY_START_ABOVE_THE_MARKER: f32 = 0.01;
const RAY_REACH: f32 = 10.0;
/// A ceiling to see that the leave comes, not a duration.
const MAX_EXIT_SECONDS: f32 = 30.0;

/// One frame after the seat placed the body.
struct SeatFrame {
    feet: Vec3,
    occupied: bool,
    pod_exit_stop: bool,
    exit_clip_time: Option<f32>,
    compass: f32,
}

/// A sampled frame from the start of the exit clip through the leave, in game units.
struct ExitPathRow {
    frame_at: usize,
    feet: Vec3,
    asked: Vec3,
    floor: Option<f32>,
    /// `None` when the leave frame no longer reports the clip.
    step_free: Option<bool>,
}

struct ExitPathJudgement {
    last_free_frame: Option<usize>,
    start_floor: Option<f32>,
    past_edge: Option<(usize, f32)>,
    failures: Vec<String>,
}

fn judge_exit_path(rows: &[ExitPathRow], marker: Vec3, contact_offset: f32) -> ExitPathJudgement {
    let mut failures = Vec::new();
    let first_blocked = rows.iter().position(|row| row.step_free == Some(false));
    let last_free_frame = judge_free_stretch(rows, marker, first_blocked, &mut failures);
    let start_floor = rows.first().and_then(|row| row.floor);
    let climb = judge_climb_and_floor(
        rows,
        first_blocked,
        start_floor,
        contact_offset,
        &mut failures,
    );
    if let Some((at, _)) = climb {
        failures.extend(judge_distance_after_climb(&rows[at..]));
    }
    ExitPathJudgement {
        last_free_frame,
        start_floor,
        past_edge: climb.map(|(at, floor)| (rows[at].frame_at, floor)),
        failures,
    }
}

fn judge_free_stretch(
    rows: &[ExitPathRow],
    marker: Vec3,
    first_blocked: Option<usize>,
    failures: &mut Vec<String>,
) -> Option<usize> {
    let tolerance = POSITION_TOLERANCE_GAME_UNITS;
    let free = &rows[..first_blocked.unwrap_or(rows.len())];
    let mut free_rows = free.iter().filter(|row| row.step_free.is_some());
    if first_blocked.is_some()
        && !free_rows
            .clone()
            .any(|row| row.asked.distance(marker) > tolerance)
    {
        failures.push("no free stretch".to_owned());
    }
    if let Some(row) = free_rows
        .clone()
        .find(|row| row.feet.distance(row.asked) > tolerance)
    {
        failures.push(format!(
            "body off the table on the free stretch at frame {}: feet {}, asked {}",
            row.frame_at, row.feet, row.asked
        ));
    }
    free_rows.next_back().map(|row| row.frame_at)
}

fn judge_climb_and_floor(
    rows: &[ExitPathRow],
    first_blocked: Option<usize>,
    start_floor: Option<f32>,
    contact_offset: f32,
    failures: &mut Vec<String>,
) -> Option<(usize, f32)> {
    let blocked = first_blocked?;
    let Some(start_floor) = start_floor else {
        failures.push("no floor under the body at the start of the clip".to_owned());
        return None;
    };
    let climb = rows[blocked..rows.len() - 1]
        .iter()
        .enumerate()
        .find_map(|(at, row)| {
            row.floor
                .filter(|floor| floor - start_floor > contact_offset)
                .map(|floor| (blocked + at, floor))
        });
    let Some((at, _)) = climb else {
        failures.push("never gets past the edge before the leave".to_owned());
        return None;
    };
    let tolerance = POSITION_TOLERANCE_GAME_UNITS;
    if let Some(row) = rows[at..].iter().find(|row| {
        row.floor
            .is_none_or(|floor| (row.feet.z - floor).abs() > contact_offset + tolerance)
    }) {
        failures.push(format!(
            "feet off the floor after the edge at frame {}: feet {}, floor {:?}",
            row.frame_at, row.feet.z, row.floor
        ));
    }
    climb
}

fn judge_distance_after_climb(rows: &[ExitPathRow]) -> Option<String> {
    let tolerance = POSITION_TOLERANCE_GAME_UNITS;
    let mut best = f32::INFINITY;
    for row in rows {
        let distance = (row.feet - row.asked).truncate().length();
        best = best.min(distance);
        if distance - best > tolerance {
            return Some(format!(
                "body drifts away from the table after the edge at frame {}: distance {distance}, best {best}",
                row.frame_at
            ));
        }
    }
    None
}

/// The run: the seat's marker, every frame from the one that placed the body, the frame indices
/// of the exit request and of the leave, and the pod's reply to the request.
struct SeatRun {
    marker: Vec3,
    /// The pod's rotation plus its marker's heading as the install gives them, in compass degrees.
    seat_compass: f32,
    /// The view yaw the seat's facing left in the camera, which every frame sent to the sim.
    yaw: f32,
    frames: Vec<SeatFrame>,
    request: usize,
    leave: usize,
    pod_reply: String,
    /// The pod's graph state path and active clips at named moments of the run.
    pod_states: Vec<(&'static str, String)>,
    /// What the sim logged at warning level during the run.
    warnings: String,
}

fn steps(seconds: f32) -> usize {
    (seconds / FIXED_DT).round() as usize
}

/// The view as the game's frame loop sends it before every sim tick.
fn feed_the_view(cell: &mut MovingCell, camera: &CameraController) {
    cell.sim
        .apply(SimCommand::SetPlayerInput(PlayerInput::looking(
            camera.yaw(),
            camera.pitch(),
        )));
}

fn pod_state(cell: &MovingCell, pod: crate::sim::EntityId) -> String {
    let clips: Vec<_> = cell
        .objects
        .graph_active_clips(pod)
        .unwrap_or_default()
        .into_iter()
        .map(|clip| (clip.name, clip.time, clip.single_play_left))
        .collect();
    format!(
        "state path {:?}, active clips (name, time, single-play time left) {clips:?}",
        cell.objects.graph_state_path(pod)
    )
}

/// Takes what the pod raised since the last call.
fn pod_raised_exit_stop(cell: &mut MovingCell) -> bool {
    cell.objects
        .take_markers()
        .iter()
        .any(|marker| marker.key == POD && same_animation_event(&marker.name, POD_EXIT_STOP))
}

fn record(cell: &mut MovingCell, camera: &CameraController) -> SeatFrame {
    feed_the_view(cell, camera);
    cell.frame();
    SeatFrame {
        feet: cell.feet(),
        occupied: cell.sim.player_furniture().is_some(),
        pod_exit_stop: pod_raised_exit_stop(cell),
        exit_clip_time: cell
            .sim
            .player_active_clip_states()
            .into_iter()
            .find(|clip| clip.name.as_deref() == Some(EXIT_CLIP))
            .map(|clip| clip.time),
        compass: compass_heading_degrees(camera.yaw()),
    }
}

/// The pod's side of the exit request as the occupant's activation sends it: its graph takes the
/// event, a pod that runs no graph toggles once.
fn request_the_pods_exit(cell: &mut MovingCell, pod: crate::sim::EntityId) -> String {
    let reply = cell.objects.send_event(pod, EXIT_REQUEST_EVENT);
    match &reply {
        GraphReply::NoGraph => cell
            .objects
            .toggle(pod, None)
            .unwrap_or_else(|error| panic!("the pod's toggle: {error}")),
        GraphReply::Accepted { .. } => {}
        GraphReply::Ignored(_) | GraphReply::Failed(_) => {
            panic!("the pod refused the exit request: {reply:?}")
        }
    }
    format!("{reply:?}")
}

fn seat_and_leave() -> SeatRun {
    seat_and_leave_observing(|_, _, _, _, _| {})
}

fn seat_and_leave_observing(
    mut observe_exit: impl FnMut(&MovingCell, usize, &SeatFrame, Vec3, f32),
) -> SeatRun {
    let log = SharedBuffer::default();
    let guard = log.capture("warn");
    let db = installed_database();
    let catalog = load_furniture_catalog(&db).expect("furniture catalog");
    let placement = db
        .placed_pose(POD)
        .expect("placed pose query")
        .expect("the pod is placed");
    let rotation_z = placement.rotation[2];
    let seat = seat_from(POD, Some(&catalog), Some(POD_BASE), || Ok(placement))
        .unwrap_or_else(|refusal| panic!("the pod does not seat: {refusal}"));
    let marker = Vec3::from(seat.position);
    let marker_heading = catalog.get(POD_BASE).expect("the pod's base").markers[0].heading_degrees;
    let seat_compass = (rotation_z.to_degrees() + marker_heading).rem_euclid(360.0);

    let mut interior = interior_cell(VAULT_111_CRYO);
    let pod = refr_entity_id(POD);
    let animated = take_animated(&mut interior, pod);
    let mut cell = MovingCell::new(interior, animated);
    let assets = resolve_asset_root(
        &AssetRootEnv::from_process(),
        Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .expect("set OPENFO4_INSTALL_DIR to a converted installation");
    let animation = load_first_person_animation(
        assets.to_str().expect("UTF-8 install path"),
        &db,
        GraphSeed::Fixed,
    )
    .expect("first-person animation");
    cell.sim
        .install_player_animation(Box::new(PlayerAnimation::new(
            animation.animator,
            db.get_weapon_keywords().expect("weapon keywords"),
            original_settings(),
        )));

    cell.sim.apply(SimCommand::TeleportPlayer {
        pos: seat.engine_position(),
    });
    cell.sim.apply(SimCommand::SitInFurniture {
        reference: POD.to_owned(),
    });
    cell.sim.begin_furniture_animation(&seat.keywords);
    let mut camera = CameraController::new(1.0, 1.0);
    camera.set_look(BEFORE_THE_SIT_YAW, 0.0);
    face_the_seat(&mut camera, &seat);
    let seat_reply = cell.objects.send_event(pod, POD_SEAT_EVENT);
    eprintln!("the pod's reply to {POD_SEAT_EVENT}: {seat_reply:?}");
    let placed = (0..MAX_COLLIDER_TICKS).any(|_| {
        feed_the_view(&mut cell, &camera);
        cell.frame();
        let debug = cell.sim.player_debug();
        debug.spawned && !debug.waiting_for_ground
    });
    assert!(placed, "the seat never placed the body");
    let below = cell.sim.debug_ray_hit(
        seat.engine_position() + Vec3::Y * RAY_START_ABOVE_THE_MARKER,
        Vec3::NEG_Y,
        RAY_REACH,
    );
    eprintln!(
        "first collider below the marker: {:?}",
        below.map(|hit| (hit.mesh_path, hit.ref_id, hit.dist))
    );

    let mut frames = vec![SeatFrame {
        feet: cell.feet(),
        occupied: cell.sim.player_furniture().is_some(),
        pod_exit_stop: pod_raised_exit_stop(&mut cell),
        exit_clip_time: cell
            .sim
            .player_active_clip_states()
            .into_iter()
            .find(|clip| clip.name.as_deref() == Some(EXIT_CLIP))
            .map(|clip| clip.time),
        compass: compass_heading_degrees(camera.yaw()),
    }];
    frames.extend((0..steps(SEATED_SECONDS)).map(|_| record(&mut cell, &camera)));

    let request = frames.len();
    cell.sim.send_furniture_event(EXIT_REQUEST_EVENT);
    cell.sim.apply(SimCommand::BeginFurnitureExit);
    let pod_reply = request_the_pods_exit(&mut cell, pod);
    let mut pod_states = vec![("right after the exit request", pod_state(&cell, pod))];
    for _ in 0..steps(MAX_EXIT_SECONDS) {
        let frame = record(&mut cell, &camera);
        let left = !frame.occupied;
        observe_exit(&cell, frames.len(), &frame, marker, camera.yaw());
        frames.push(frame);
        if left {
            break;
        }
    }
    let leave = frames.len() - 1;
    assert!(!frames[leave].occupied, "the player never left the pod");
    pod_states.push(("at the leave", pod_state(&cell, pod)));
    frames.extend((0..steps(AFTER_THE_LEAVE_SECONDS)).map(|_| record(&mut cell, &camera)));
    pod_states.push(("after the leave", pod_state(&cell, pod)));
    drop(guard);
    SeatRun {
        marker,
        seat_compass,
        yaw: camera.yaw(),
        frames,
        request,
        leave,
        pod_reply,
        pod_states,
        warnings: log.drain(),
    }
}

impl SeatRun {
    fn seconds_after_request(&self, frame: usize) -> f32 {
        (frame + 1 - self.request) as f32 * FIXED_DT
    }

    fn report(&self) {
        let exit_stop = (self.request..self.frames.len()).find(|&at| self.frames[at].pod_exit_stop);
        let farthest_seated = self.frames[..self.leave]
            .iter()
            .map(|frame| frame.feet.distance(self.marker))
            .fold(0.0_f32, f32::max);
        eprintln!(
            "marker {}; pod reply {}; farthest from the marker while seated {farthest_seated}; \
             pod's {POD_EXIT_STOP} {:?} s after the request with the player's {EXIT_CLIP} at {:?} s; \
             leave {} s after the request, {EXIT_CLIP} last at {:?} s",
            self.marker,
            self.pod_reply,
            exit_stop.map(|at| self.seconds_after_request(at)),
            exit_stop.and_then(|at| self.frames[at].exit_clip_time),
            self.seconds_after_request(self.leave),
            self.frames[self.leave - 1].exit_clip_time,
        );
        eprintln!("view yaw sent every frame: {}", self.yaw);
        for (when, state) in &self.pod_states {
            eprintln!("the pod {when}: {state}");
        }
        eprintln!("warnings of the run:\n{}", self.warnings);
        for (at, frame) in self.frames.iter().enumerate().skip(self.leave).step_by(6) {
            eprintln!(
                "after the leave {:.3} s: feet {} ({} from the marker)",
                self.seconds_after_request(at) - self.seconds_after_request(self.leave),
                frame.feet,
                frame.feet.distance(self.marker)
            );
        }
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_seated_player_follows_the_exit_clip_until_collision_then_stands_on_the_raised_floor_without_falling_farther_behind()
 {
    let table = ReferenceFrame::of_clip(POD_EXIT_CLIP);
    let asked_at = |clip_time, marker, yaw| {
        marker
            + (table.world_displacement_at(clip_time, yaw) - table.world_displacement_at(0.0, yaw))
    };
    let engine_feet = |feet: Vec3| position_to_engine(feet.x, feet.y, feet.z);
    let mut rows = Vec::new();
    let mut last_asked = None;
    let run = seat_and_leave_observing(|cell, frame_at, frame, marker, yaw| {
        let asked = frame
            .exit_clip_time
            .map(|clip_time| asked_at(clip_time, marker, yaw));
        if let Some(table_position) = asked.or(last_asked) {
            let step =
                asked.map(|end| (engine_feet(last_asked.unwrap_or(marker)), engine_feet(end)));
            let (step_free, floor) = cell.sim.furniture_clip_probe(step);
            rows.push(ExitPathRow {
                frame_at,
                feet: frame.feet,
                asked: table_position,
                floor: floor.map(|height| height * UNITS_FROM_ENGINE),
                step_free,
            });
            last_asked = Some(table_position);
        }
    });
    run.report();
    let seated = &run.frames[..run.leave];
    let first_clip = seated
        .iter()
        .position(|frame| frame.exit_clip_time.is_some());
    let missing_after_start = first_clip.map_or(0, |start| {
        seated[start..]
            .iter()
            .filter(|frame| frame.exit_clip_time.is_none())
            .count()
    });
    let first_exit_stop = run.frames.iter().position(|frame| frame.pod_exit_stop);
    eprintln!(
        "request frame {}, first clip frame {first_clip:?}, leave frame {}, seated frames missing clip after start {missing_after_start}, first pod exit stop frame {first_exit_stop:?}",
        run.request, run.leave
    );
    eprintln!(
        "the {EXIT_CLIP} table's lift over the clip, lowest and highest (game units): {:?}",
        table.up_range()
    );
    for frame in seated {
        if let Some(clip_time) = frame.exit_clip_time {
            let miss = frame.feet - asked_at(clip_time, run.marker, run.yaw);
            eprintln!(
                "clip frame: time {clip_time}, feet.y-asked.y {}, feet.z-asked.z {}, feet.x {}",
                miss.y, miss.z, frame.feet.x
            );
        }
    }

    assert_exit_lifecycle(&run, first_clip);

    let offset = SimWorld::furniture_clip_contact_offset() * UNITS_FROM_ENGINE;
    let judgement = judge_exit_path(&rows, run.marker, offset);
    eprintln!(
        "last free frame {:?}, floor at start {:?}, floor past the edge {:?}, first frame past the edge {:?}",
        judgement.last_free_frame,
        judgement.start_floor,
        judgement.past_edge.map(|(_, floor)| floor),
        judgement.past_edge.map(|(at, _)| at),
    );
    assert!(
        judgement.failures.is_empty(),
        "exit path (game units): {}\nwarnings:\n{}",
        judgement.failures.join("\n"),
        run.warnings
    );
}

fn assert_exit_lifecycle(run: &SeatRun, first_clip: Option<usize>) {
    let seated = &run.frames[..run.leave];
    assert!(run.request > 0 && run.request < run.leave && run.leave < run.frames.len());
    assert!(
        !run.frames[..run.request]
            .iter()
            .any(|frame| frame.pod_exit_stop),
        "the pod raised {POD_EXIT_STOP} before the exit request"
    );
    assert!(
        run.frames[run.request..run.leave]
            .iter()
            .any(|frame| frame.pod_exit_stop),
        "the pod did not raise {POD_EXIT_STOP} between the exit request and the leave"
    );
    let clip_start = first_clip.expect("no frame before the leave plays the exit clip");
    assert!(
        clip_start >= run.request,
        "the exit clip starts at frame {clip_start} before the request at {}",
        run.request
    );

    let off_the_marker: Vec<(usize, Vec3)> = seated[..clip_start]
        .iter()
        .enumerate()
        .filter(|(_, frame)| frame.feet.distance(run.marker) > REST_JITTER)
        .map(|(at, frame)| (at, frame.feet))
        .collect();
    assert_eq!(
        off_the_marker,
        [],
        "before the {EXIT_CLIP} clip, marker {}",
        run.marker
    );

    let missing_clip: Vec<usize> = (clip_start..run.leave)
        .filter(|&at| run.frames[at].exit_clip_time.is_none())
        .take(10)
        .collect();
    assert!(
        missing_clip.is_empty(),
        "frames without the {EXIT_CLIP} clip: {missing_clip:?}"
    );
}

mod clip_judgement_tests {
    use super::*;

    fn offset() -> f32 {
        SimWorld::furniture_clip_contact_offset() * UNITS_FROM_ENGINE
    }

    fn path() -> [ExitPathRow; 6] {
        let height = 2.0 * offset();
        [
            (0, 0.0, 0.0, 0.0, Some(true)),
            (1, 1.0, 1.0, 0.0, Some(true)),
            (2, 2.0, 1.0, 0.0, Some(false)),
            (3, 3.0, 2.0, height, Some(false)),
            (4, 4.0, 3.0, height, Some(true)),
            (5, 4.0, 3.0, height, None),
        ]
        .map(|(frame_at, asked, feet, floor, step_free)| ExitPathRow {
            frame_at,
            asked: Vec3::X * asked,
            feet: Vec3::new(feet, 0.0, floor),
            floor: Some(floor),
            step_free,
        })
    }

    fn judge(rows: &[ExitPathRow]) -> ExitPathJudgement {
        judge_exit_path(rows, Vec3::ZERO, offset())
    }

    fn only_failure(rows: &[ExitPathRow], expected: &str) {
        let failures = judge(rows).failures;
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].starts_with(expected), "{failures:?}");
    }

    #[test]
    fn follows_the_free_stretch_then_crosses_the_edge_and_stays_on_the_floor() {
        let result = judge(&path());
        assert!(result.failures.is_empty(), "{:?}", result.failures);
        assert_eq!(result.last_free_frame, Some(1));
        assert_eq!(result.start_floor, Some(0.0));
        assert_eq!(result.past_edge, Some((3, 2.0 * offset())));
    }

    #[test]
    fn rejects_a_three_dimensional_miss_on_the_free_stretch() {
        let mut rows = path();
        rows[1].feet.z += 2.0 * POSITION_TOLERANCE_GAME_UNITS;
        only_failure(&rows, "body off the table on the free stretch");
    }

    #[test]
    fn rejects_feet_above_the_raised_floor_at_the_leave() {
        let mut rows = path();
        rows[5].feet.z += offset() + 2.0 * POSITION_TOLERANCE_GAME_UNITS;
        only_failure(&rows, "feet off the floor after the edge");
    }

    #[test]
    fn rejects_horizontal_drift_relative_to_the_best_distance_not_the_previous_frame() {
        let mut rows = path();
        rows[4].feet.x -= POSITION_TOLERANCE_GAME_UNITS;
        rows[5].feet.x -= 2.0 * POSITION_TOLERANCE_GAME_UNITS;
        only_failure(&rows, "body drifts away from the table after the edge");
    }

    #[test]
    fn catches_up_with_the_table_after_the_edge() {
        let mut rows = path();
        for row in &mut rows[4..] {
            row.feet.x = row.asked.x;
        }
        let result = judge(&rows);
        assert!(result.failures.is_empty(), "{:?}", result.failures);
    }

    #[test]
    fn reaching_the_raised_floor_only_at_the_leave_is_too_late() {
        let mut rows = path();
        for row in &mut rows[3..5] {
            row.floor = Some(0.0);
            row.feet.z = 0.0;
        }
        only_failure(&rows, "never gets past the edge before the leave");
    }

    #[test]
    fn a_blocked_step_before_any_meaningful_free_motion_fails() {
        let mut rows = path();
        rows[1].step_free = Some(false);
        only_failure(&rows, "no free stretch");
    }

    #[test]
    fn judges_the_whole_path_when_no_step_is_blocked() {
        let mut rows = path();
        for row in &mut rows[..5] {
            row.step_free = Some(true);
            row.floor = Some(0.0);
            row.feet = row.asked;
        }
        let result = judge(&rows);
        assert!(result.failures.is_empty(), "{:?}", result.failures);
        assert_eq!(result.last_free_frame, Some(4));
        rows[4].feet.z += 2.0 * POSITION_TOLERANCE_GAME_UNITS;
        only_failure(&rows, "body off the table on the free stretch at frame 4");
    }

    fn lifecycle() -> SeatRun {
        SeatRun {
            marker: Vec3::ZERO,
            seat_compass: 0.0,
            yaw: 0.0,
            frames: [
                (true, false, None),
                (true, false, Some(0.0)),
                (true, true, Some(FIXED_DT)),
                (false, false, None),
            ]
            .map(|(occupied, pod_exit_stop, exit_clip_time)| SeatFrame {
                feet: Vec3::ZERO,
                occupied,
                pod_exit_stop,
                exit_clip_time,
                compass: 0.0,
            })
            .into(),
            request: 1,
            leave: 3,
            pod_reply: String::new(),
            pod_states: Vec::new(),
            warnings: String::new(),
        }
    }

    #[test]
    #[should_panic(expected = "before the exit request")]
    fn rejects_an_early_exit_event() {
        let mut run = lifecycle();
        run.frames[0].pod_exit_stop = true;
        assert_exit_lifecycle(&run, Some(1));
    }

    #[test]
    #[should_panic(expected = "between the exit request and the leave")]
    fn rejects_a_missing_exit_event() {
        let mut run = lifecycle();
        run.frames[2].pod_exit_stop = false;
        assert_exit_lifecycle(&run, Some(1));
    }

    #[test]
    #[should_panic(expected = "frames without the")]
    fn rejects_a_gap_in_the_clip() {
        let mut run = lifecycle();
        run.frames[2].exit_clip_time = None;
        assert_exit_lifecycle(&run, Some(1));
    }

    #[test]
    #[should_panic(expected = "marker")]
    fn rejects_motion_off_the_marker_before_the_clip() {
        let mut run = lifecycle();
        run.frames[0].feet.x = 2.0 * REST_JITTER;
        assert_exit_lifecycle(&run, Some(1));
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn after_the_leave_the_body_remains_off_the_marker() {
    let run = seat_and_leave();
    run.report();

    let last = run.frames.last().unwrap();
    assert!(
        last.feet.distance(run.marker) > REST_JITTER,
        "feet {} on the marker {}",
        last.feet,
        run.marker
    );
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_view_faces_the_pods_rotation_plus_marker_heading_from_the_sit_to_the_exit_request_and_after_the_leave()
 {
    let run = seat_and_leave();

    let off_the_seat_heading: Vec<(&str, f32)> = [
        ("right after the sit", 0),
        ("before the exit request", run.request - 1),
        ("after the leave", run.frames.len() - 1),
    ]
    .into_iter()
    .map(|(when, at)| (when, run.frames[at].compass))
    .filter(|&(_, compass)| {
        relative_bearing_degrees(compass, run.seat_compass).abs() > COMPASS_TOLERANCE_DEGREES
    })
    .collect();

    assert_eq!(
        off_the_seat_heading,
        [],
        "seat heading {}",
        run.seat_compass
    );
}
