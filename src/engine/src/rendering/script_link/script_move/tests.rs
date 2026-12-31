use std::time::Duration;

use super::*;
use crate::anim::object_graph::ObjectGraphs;
use crate::assets::db::test_support::installed_database;
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{boolean, float, func, id, none, script};
use crate::papyrus::test_vm::{FunctionExt, Harness, Scripts};
use crate::random::test_support::ScriptedRandom;
use crate::rendering::animated_objects::{AnimatedObjectEvent, AnimatedObjects, GraphReply};
use crate::rendering::script_link::{EngineAction, ScriptLink};
use crate::rendering::world_streamer::real_install::{installed_asset_root, interior_cell};
use crate::sim::test_world::{JointRay, downward_ray_against_joint, tick};
use crate::sim::{EyeHeights, PlayerMovement, SimCommand, SimWorld, WorldClock, refr_entity_id};

fn player_move(target: &str, offset: [f32; 3], match_rotation: bool) -> MoveReference {
    let name = "PlayerMove";
    let [x, y, z] = offset;
    let body = func("OnInit").method(
        "MoveTo",
        id("self"),
        "::nonevar",
        vec![
            id("::Marker_var"),
            float(x),
            float(y),
            float(z),
            boolean(match_rotation),
        ],
    );
    let scripts = Scripts::with_base_types().add(
        script(name)
            .parent("ObjectReference")
            .variable("::Marker_var", "ObjectReference", none())
            .auto_property("Marker", "ObjectReference", "::Marker_var")
            .function(body),
    );
    let mut link = ScriptLink::new(
        scripts.clone().source(),
        Box::new(ScriptedRandom::silent()),
        Default::default(),
        Duration::from_millis(1),
    );
    let mut vm = Harness::new(scripts);
    let properties = parse_properties(&format!(
        r#"[{{"name":"Marker","type":"object","value":{{"form_key":"{target}","alias":-1}}}}]"#
    ))
    .expect("marker property");
    vm.attach_with(PLAYER_REF, name, &properties);
    let actions = link.apply(vm.run());
    let [EngineAction::MoveReference(request)] = actions.as_slice() else {
        panic!("expected one MoveReference action, got {actions:?}");
    };
    assert_eq!(request.subject, PLAYER_REF);
    assert_eq!(request.target, target);
    request.clone()
}

#[test]
fn player_move_uses_bethesda_offsets_and_matches_yaw_only_when_requested() {
    let marker = PlacedPose {
        position: [120.0, -180.0, 40.0],
        rotation: [0.1, 0.2, std::f32::consts::PI],
    };
    let mut camera = CameraController::new(1.0, 1.0);
    for matches in [true, false] {
        camera.set_look(0.2, -0.3);
        let request = player_move("marker", [20.0, -30.0, 8.0], matches);
        let destination = request.destination(marker).unwrap();
        let pos = player_destination(&mut camera, &destination);
        assert!(pos.abs_diff_eq(Vec3::new(14.0, 4.8, 21.0), 0.001));
        let expected = if matches {
            std::f32::consts::FRAC_PI_2
        } else {
            0.2
        };
        assert!((camera.yaw() - expected).abs() < 0.001);
        assert!((camera.pitch() + 0.3).abs() < 0.001);
    }
}

#[test]
fn only_a_move_of_the_player_moves_anything() {
    let mut request = player_move("marker", [0.0; 3], true);
    assert!(request.moves_player());
    request.subject = PLAYER_REF.to_ascii_lowercase();
    assert!(request.moves_player());
    request.subject = "01B29E:Fallout4.esm".into();
    assert!(!request.moves_player());
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn real_install_move_to_respec_marker_places_player_on_lowered_elevator() {
    const CELL: &str = "0016D8:Fallout4.esm";
    const ELEVATOR: &str = "0244EB:Fallout4.esm";
    const MARKER: &str = "01B29E:Fallout4.esm";
    const FRAME_SECONDS: f32 = 1.0 / 60.0;
    /// Far longer than the 0.03 s clip of the elevator's `Stage2Idle` in the converted data.
    const FOLLOW_ON_SECONDS: f32 = 1.0;
    /// Engine units (Y up, 1 unit = 10 game units, `bethesda_space.rs`), the units of the car's world matrix and its joint poses.
    const LOWERED_DECK_DROP: f32 = 157.4;
    const TICKS_TO_REST: u32 = 120;
    let cell = interior_cell(CELL);
    let elevator = refr_entity_id(ELEVATOR);
    let car = cell
        .animated_refs
        .into_iter()
        .find(|r| r.entity == elevator)
        .expect("elevator animation in Vault111Cryo");
    let rest_height = car.world.w_axis.y;
    let skeleton = &car.rig.asset.skeleton;
    let platform = skeleton.index_of("b_Platform").expect("platform joint");
    let deck = skeleton
        .index_of("Cylinder001 (190 Radius)")
        .expect("deck shape joint");
    let mut animation = AnimatedObjects::with_graphs(ObjectGraphs::new(&installed_asset_root()));
    animation.apply_events(vec![AnimatedObjectEvent::Added(car)]);
    let GraphReply::Accepted {
        time_left: Some(seconds),
    } = animation.send_event(elevator, "Stage2")
    else {
        panic!("the elevator's graph did not start a clip for Stage2")
    };
    assert_ne!(
        animation.graph_state_path(elevator).as_deref(),
        Some("Stage2Idle"),
        "the graph is in Stage2Idle as soon as it takes Stage2, before the clip played"
    );
    let frames = (seconds / FRAME_SECONDS).ceil() as u32;
    for _ in 0..frames {
        animation.tick(FRAME_SECONDS);
    }
    assert_eq!(
        animation.graph_state_path(elevator).as_deref(),
        Some("Stage2Idle")
    );
    let follow_on_frames = (FOLLOW_ON_SECONDS / FRAME_SECONDS).ceil() as u32;
    let settled = (0..follow_on_frames).any(|_| {
        if !animation.is_playing(elevator) {
            return true;
        }
        animation.tick(FRAME_SECONDS);
        false
    });
    assert!(
        settled,
        "Stage2Idle still plays {FOLLOW_ON_SECONDS} s after the clip for Stage2 ended"
    );
    let joint_pose = |joint| {
        animation
            .kinematic_poses()
            .iter()
            .find(|pose| pose.entity == elevator && pose.joint == joint)
            .unwrap_or_else(|| panic!("no kinematic pose for joint {joint}"))
            .translation
    };
    let platform_pose = joint_pose(platform);
    assert!(
        (rest_height - platform_pose.y - LOWERED_DECK_DROP).abs() < 0.1,
        "stage2 lowered b_Platform to {platform_pose:?} from rest height {rest_height}",
    );
    assert!(joint_pose(deck).abs_diff_eq(platform_pose, 0.001));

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
    let poses = animation.kinematic_poses();
    assert!(
        !poses.is_empty(),
        "lowered elevator must have moving collision"
    );
    sim.set_kinematic_poses(poses);
    tick(&mut sim, 3);

    let marker = installed_database().placed_pose(MARKER).unwrap().unwrap();
    let destination = player_move(MARKER, [0.0; 3], true)
        .destination(marker)
        .unwrap();
    let mut camera = CameraController::new(1.0, 1.0);
    let pos = player_destination(&mut camera, &destination);

    for origin in [pos + Vec3::Y, pos] {
        let JointRay::Hit { on_joint, height } =
            downward_ray_against_joint(&sim, origin, elevator, deck)
        else {
            panic!("the downward ray from {origin:?} found no deck body or no collider");
        };
        assert!(
            on_joint,
            "downward ray from {origin:?} hit a non-deck collider"
        );
        assert!(
            origin.y - height > 0.0,
            "the ray from {origin:?} reports distance 0: it starts inside the deck, not above it"
        );
        assert!(
            (-1.0..=0.0).contains(&(height - pos.y)),
            "deck hit at {height} is not within one unit below marker {pos:?}"
        );
    }

    sim.apply(SimCommand::TeleportPlayer { pos: pos + Vec3::Y });
    tick(&mut sim, 3);
    let deck = sim
        .player_body()
        .expect("control spawn above the deck")
        .feet;
    assert!(
        sim.player_debug().grounded && (-1.0..=0.0).contains(&(deck.y - pos.y)),
        "control did not find the deck: marker {pos:?}, feet {deck:?}",
    );

    sim.apply(SimCommand::TeleportPlayer { pos });
    tick(&mut sim, 3);
    let feet = sim.player_body().expect("MoveTo spawned the player").feet;
    assert!(
        sim.player_debug().grounded && feet.abs_diff_eq(deck, 0.05),
        "MoveTo to {MARKER} at {pos:?}: feet {feet:?}, expected deck {deck:?}",
    );

    tick(&mut sim, TICKS_TO_REST);
    let at_rest = sim.player_body().expect("MoveTo spawned the player").feet;
    assert!(
        sim.player_debug().grounded && at_rest.abs_diff_eq(deck, 0.05),
        "after {TICKS_TO_REST} more ticks the player at {MARKER} is at {at_rest:?}, expected deck {deck:?}",
    );
}
