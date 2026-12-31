//! The player seated in the wake-up pod of the converted `Vault111Cryo` and asked to leave it,
//! with the pod's own collision and clips and the player's real furniture graph in one sim: where
//! the body is from the seat to the leave and after it. Ignored by default (needs an installation).

use std::path::Path;

use glam::Vec3;

use super::moving_cell_harness::{MAX_COLLIDER_TICKS, MovingCell, REST_JITTER, take_animated};
use super::real_install::interior_cell;
use crate::anim::actor::first_person::{GraphSeed, load_first_person_animation};
use crate::assets::db::test_support::installed_database;
use crate::assets::furniture_catalog::load_furniture_catalog;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::bethesda_space::{compass_heading_degrees, relative_bearing_degrees};
use crate::papyrus::same_animation_event;
use crate::rendering::animated_objects::GraphReply;
use crate::rendering::camera::CameraController;
use crate::rendering::furniture_seat::{EXIT_REQUEST_EVENT, face_the_seat, seat_from};
use crate::sim::mouse_look::tests::original_settings;
use crate::sim::player_anim::PlayerAnimation;
use crate::sim::{FIXED_DT, SimCommand, refr_entity_id};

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

/// The run: the seat's marker, every frame from the one that placed the body, the frame indices
/// of the exit request and of the leave, and the pod's reply to the request.
struct SeatRun {
    marker: Vec3,
    /// The pod's rotation plus its marker's heading as the install gives them, in compass degrees.
    seat_compass: f32,
    frames: Vec<SeatFrame>,
    request: usize,
    leave: usize,
    pod_reply: String,
}

fn steps(seconds: f32) -> usize {
    (seconds / FIXED_DT).round() as usize
}

/// Takes what the pod raised since the last call.
fn pod_raised_exit_stop(cell: &mut MovingCell) -> bool {
    cell.objects
        .take_markers()
        .iter()
        .any(|marker| marker.key == POD && same_animation_event(&marker.name, POD_EXIT_STOP))
}

fn record(cell: &mut MovingCell, camera: &CameraController) -> SeatFrame {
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
        exit_clip_time: None,
        compass: compass_heading_degrees(camera.yaw()),
    }];
    frames.extend((0..steps(SEATED_SECONDS)).map(|_| record(&mut cell, &camera)));

    let request = frames.len();
    cell.sim.send_furniture_event(EXIT_REQUEST_EVENT);
    cell.sim.apply(SimCommand::BeginFurnitureExit);
    let pod_reply = request_the_pods_exit(&mut cell, pod);
    for _ in 0..steps(MAX_EXIT_SECONDS) {
        let frame = record(&mut cell, &camera);
        let left = !frame.occupied;
        frames.push(frame);
        if left {
            break;
        }
    }
    let leave = frames.len() - 1;
    assert!(!frames[leave].occupied, "the player never left the pod");
    frames.extend((0..steps(AFTER_THE_LEAVE_SECONDS)).map(|_| record(&mut cell, &camera)));
    SeatRun {
        marker,
        seat_compass,
        frames,
        request,
        leave,
        pod_reply,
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
fn the_seated_player_stays_on_the_pods_marker_from_the_seat_through_the_pods_whole_clip_to_the_leave()
 {
    let run = seat_and_leave();
    run.report();

    let off_the_marker: Vec<(usize, Vec3)> = run.frames[..run.leave]
        .iter()
        .enumerate()
        .filter(|(_, frame)| frame.feet.distance(run.marker) > REST_JITTER)
        .map(|(at, frame)| (at, frame.feet))
        .collect();
    assert_eq!(off_the_marker, [], "marker {}", run.marker);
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
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn after_the_leave_the_pods_collision_returns_and_pushes_the_body_off_the_marker() {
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
