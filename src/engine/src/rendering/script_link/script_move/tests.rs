use std::time::Duration;

use super::*;
use crate::assets::db::test_support::installed_database;
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{boolean, float, func, id, none, script};
use crate::papyrus::test_vm::{FunctionExt, Harness, Scripts};
use crate::random::test_support::ScriptedRandom;
use crate::rendering::animated_objects::{AnimatedObjectEvent, AnimatedObjects};
use crate::rendering::script_link::{EngineAction, ScriptLink};
use crate::rendering::world_streamer::real_install::interior_cell;
use crate::sim::test_world::tick;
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
#[ignore = "end-to-end proof: the model's stage2 clip plays, but no kinematic pose of 0244EB carries its b_Platform motion to the deck shapes under b_Platform, so no deck lies under the marker"]
fn real_install_move_to_respec_marker_places_player_on_lowered_elevator() {
    const CELL: &str = "0016D8:Fallout4.esm";
    const ELEVATOR: &str = "0244EB:Fallout4.esm";
    const MARKER: &str = "01B29E:Fallout4.esm";
    let cell = interior_cell(CELL);
    let elevator = refr_entity_id(ELEVATOR);
    let car = cell
        .animated_refs
        .into_iter()
        .find(|r| r.entity == elevator)
        .expect("elevator animation in Vault111Cryo");
    let mut animation = AnimatedObjects::default();
    animation.apply_events(vec![AnimatedObjectEvent::Added(car)]);
    let down = animation.play_named(elevator, "stage2").unwrap();
    animation.tick(down.length);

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

    sim.apply(SimCommand::TeleportPlayer { pos: pos + Vec3::Y });
    tick(&mut sim, 3);
    let deck = sim
        .player_body()
        .expect("control spawn above the deck")
        .feet;
    assert!(
        sim.player_debug().grounded && (0.0..1.0).contains(&(deck.y - pos.y)),
        "control did not find the deck: marker {pos:?}, feet {deck:?}",
    );

    sim.apply(SimCommand::TeleportPlayer { pos });
    tick(&mut sim, 3);
    let feet = sim.player_body().expect("MoveTo spawned the player").feet;
    assert!(
        sim.player_debug().grounded && feet.abs_diff_eq(deck, 0.05),
        "MoveTo to {MARKER} at {pos:?}: feet {feet:?}, expected deck {deck:?}",
    );
}
