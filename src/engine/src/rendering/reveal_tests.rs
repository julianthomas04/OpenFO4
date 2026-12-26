//! The world is revealed only once the scripts are released, and the inputs that reach scripts
//! wait for the reveal.

use super::grab_input::{CarryContext, carry_key_counts};
use super::hook_world::HookWorld;
use super::quick_loot_input::{KeyEvent, ListContext, list_takes_input, opens_transfer};
use crate::game_flow::{GameFlow, Readiness, StartMode};

const PRESS: KeyEvent = KeyEvent {
    pressed: true,
    repeat: false,
    synthetic: false,
};

/// A direct start whose load is complete and whose player stands in the world, after many frames.
fn load_that_waits_for(scripts_held: bool) -> GameFlow {
    let mut flow = GameFlow::new(Vec::new(), 1, StartMode::Direct);
    let readiness = Readiness {
        full_ring_complete: true,
        world_complete: true,
        player_ready: true,
        scripts_held,
        ..Readiness::default()
    };
    for _ in 0..20 {
        flow.tick(0.1);
        flow.readiness(readiness);
    }
    flow
}

fn controls_live(flow: &GameFlow) -> bool {
    CarryContext {
        walk_mode: true,
        gameplay_input: flow.gameplay_input_enabled(),
        preview_open: false,
        menu_open: false,
    }
    .controls_live()
}

#[test]
fn the_activate_key_does_not_count_before_the_scripts_are_released_and_counts_after() {
    let held = load_that_waits_for(true);
    let released = load_that_waits_for(false);

    assert!(!carry_key_counts(controls_live(&held), false, false));
    assert!(carry_key_counts(controls_live(&released), false, false));
}

#[test]
fn the_hooks_see_the_world_as_revealed_only_after_the_scripts_are_released() {
    let sim = crate::sim::test_world::flat_world();

    assert!(!HookWorld::of(&sim, &load_that_waits_for(true)).revealed);
    assert!(HookWorld::of(&sim, &load_that_waits_for(false)).revealed);
}

#[test]
fn the_transfer_screen_of_a_container_does_not_open_before_the_scripts_are_released() {
    let opens = |flow: &GameFlow| {
        let context = ListContext {
            walk_mode: true,
            gameplay_input: flow.gameplay_input_enabled(),
            menu_open: false,
            hud_visible: true,
            list_shown: true,
        };
        opens_transfer(PRESS, false, list_takes_input(context))
    };

    assert!(!opens(&load_that_waits_for(true)));
    assert!(opens(&load_that_waits_for(false)));
}
