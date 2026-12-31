//! Where a player ends up that a script's `MoveTo` puts on the respec marker `01B29E` of
//! `Vault111Cryo`, once the elevator car (reference `0244EB`) has run its graph's `Stage2` descent: the
//! quest's own order, where the car is down when the marker is used. The converted collision of the
//! cell sits on kinematic bodies in a real `SimWorld`; `SimCommand::TeleportPlayer` is the command
//! the script effect sends. Ignored by default (needs an installation).

use glam::Vec3;

use super::moving_cell_harness::{MAX_COLLIDER_TICKS, MAX_REST_TICKS, MovingCell, take_animated};
use super::real_install::{installed_db, interior_cell};
use crate::bethesda_space;
use crate::sim::primitive_collision_real_install_tests::controller_gap;
use crate::sim::{SimCommand, refr_entity_id};

const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
const ELEVATOR: &str = "0244EB:Fallout4.esm";
const RESPEC_MARKER: &str = "01B29E:Fallout4.esm";
const DESCENT_EVENT: &str = "Stage2";
/// The state `Stage2` leads the car's graph to.
const DESCENDED_STATE: &str = "Stage2Idle";
/// Bethesda units above the marker the second deck probe starts, clear of the deck's own shapes.
const PROBE_ABOVE_MARKER: f32 = 10.0;

/// The placement of `key` in `cell`, in Bethesda units.
fn placed_position(cell: &str, key: &str) -> Vec3 {
    let placed = installed_db()
        .get_placed_objects(cell)
        .expect("the cell's placed objects read");
    let marker = placed
        .iter()
        .find(|object| object.form_key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{cell} has no placement {key}"));
    Vec3::new(
        marker.position_x as f32,
        marker.position_y as f32,
        marker.position_z as f32,
    )
}

/// The cell with the elevator car lowered by its graph's `Stage2` event, and the respec marker.
struct LoweredCar {
    respec: MovingCell,
    marker: Vec3,
    clip_length: f32,
    frames: u32,
}

impl LoweredCar {
    fn after_stage2() -> Self {
        let marker = placed_position(VAULT_111_CRYO, RESPEC_MARKER);
        let mut cell = interior_cell(VAULT_111_CRYO);
        let elevator = refr_entity_id(ELEVATOR);
        let car = take_animated(&mut cell, elevator);
        let mut respec = MovingCell::new(cell, car);
        assert!(
            respec.waits_for_surface_below(marker),
            "no collision below the marker {marker} after {MAX_COLLIDER_TICKS} ticks"
        );
        let (clip_length, frames) =
            respec.runs_event_clip_to_end(elevator, DESCENT_EVENT, DESCENDED_STATE, |_, _| {});
        Self {
            respec,
            marker,
            clip_length,
            frames,
        }
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn after_stage2_a_move_to_the_respec_marker_comes_to_rest_on_the_deck_surface_below_it() {
    let LoweredCar {
        mut respec,
        marker,
        clip_length,
        frames,
    } = LoweredCar::after_stage2();

    let deck_below_marker = respec
        .surface_below(marker)
        .unwrap_or_else(|| panic!("no surface below the marker {marker} after {DESCENT_EVENT}"));
    let deck_below_probe = respec
        .surface_below(marker + Vec3::Z * PROBE_ABOVE_MARKER)
        .unwrap_or_else(|| panic!("no surface below the probe above the marker {marker}"));

    respec.sim.apply(SimCommand::TeleportPlayer {
        pos: bethesda_space::position_to_engine(marker.x, marker.y, marker.z),
    });
    let at_rest = respec.comes_to_rest(MAX_REST_TICKS);
    let feet = respec.feet();
    let grounded = respec.sim.player_debug().grounded;

    println!(
        "{DESCENT_EVENT} of {clip_length:.2} s took {frames} frames; marker {RESPEC_MARKER} at {marker}; deck surface below the marker {deck_below_marker:.3} ({:.3} below it), \
         from {PROBE_ABOVE_MARKER} above {deck_below_probe:.3}; the player at rest: {at_rest}, grounded: {grounded}, feet {feet}, \
         {:.3} from the deck surface, {:.3} from the marker; controller gap {:.3}",
        marker.z - deck_below_marker,
        feet.z - deck_below_marker,
        feet.z - marker.z,
        controller_gap()
    );

    assert!(
        at_rest,
        "the player did not come to rest within {MAX_REST_TICKS} steps, feet {feet}"
    );
    assert!(
        grounded,
        "the player at rest is not grounded, feet {feet}, deck surface {deck_below_marker}"
    );
    assert!(
        (feet.z - deck_below_marker).abs() <= controller_gap(),
        "feet {feet} are not within the controller gap {} of the deck surface {deck_below_marker}, marker {marker}",
        controller_gap()
    );
}
