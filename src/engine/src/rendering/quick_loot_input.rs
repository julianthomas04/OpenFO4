//! The inputs of the quick-loot list. The widget's script holds no input literal, so what moves
//! the selection is the executable's and comes from measurements of the original: the mouse
//! wheel is the only input seen to move it, one stack per notch, a notch towards the user moving
//! down (job `cl_quick`); W, S, Page Down and Home did not move it (job `cl_quick`; W and S walk
//! the player), nor did the Down arrow, the only arrow key tried (job `job2a_short_list`).
//! Assumption, unmeasured: the Up arrow does not move it either, so no arrow key is bound. The
//! stop at the first and the last stack is the sim's (see
//! `SimWorld::move_quick_loot_selection`). The take is E's release (see the grab input). The key
//! that opens the transfer screen is the PC key the HUD movie's transfer hint names.

use winit::keyboard::KeyCode;

use super::container_menu::input::key_codes_of;
use crate::game_flow::WheelAccumulator;
use crate::rendering::wheel::selection_step;
use crate::sim::SimWorld;
use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

const HUD_MOVIE: &str = "HUDMenu";
/// How many hints the quick-loot widget creates.
const HINT_COUNT: usize = 3;
/// The label the widget creates its transfer hint with.
const TRANSFER_LABEL: &str = "$QuickContainerTransfer";

/// The labels and PC keys of the quick-loot widget's hints.
pub(super) struct TransferKeys {
    labels: LiteralKey,
    pc_keys: LiteralKey,
}

key_check_fields!(TransferKeys { labels, pc_keys });

pub(super) static TRANSFER_KEYS: TransferKeys = TransferKeys {
    labels: LiteralKey::texts(
        HUD_MOVIE,
        "QuickContainerWidget.<init>#new BSButtonHintData(0)",
        HINT_COUNT,
    ),
    pc_keys: LiteralKey::texts(
        HUD_MOVIE,
        "QuickContainerWidget.<init>#new BSButtonHintData(1)",
        HINT_COUNT,
    ),
};

/// The keys of the transfer hint's PC key.
pub(super) fn transfer_key_codes(layout: &UiLayout) -> Result<Vec<KeyCode>, UiLayoutError> {
    let keys = &TRANSFER_KEYS;
    let index = (0..HINT_COUNT)
        .map(|index| layout.lit_string(&keys.labels, index))
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .position(|label| label == TRANSFER_LABEL)
        .ok_or_else(|| {
            UiLayoutError::unresolved(
                HUD_MOVIE,
                keys.labels.path,
                format!("the widget creates no '{TRANSFER_LABEL}' hint"),
            )
        })?;
    let pc_key = layout.lit_string(&keys.pc_keys, index)?;
    key_codes_of(&pc_key).ok_or_else(|| {
        UiLayoutError::unresolved(
            HUD_MOVIE,
            keys.pc_keys.path,
            format!("the transfer hint's key '{pc_key}' names no key of the keyboard"),
        )
    })
}

/// What the quick-loot list's input depends on outside the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ListContext {
    pub walk_mode: bool,
    pub gameplay_input: bool,
    pub menu_open: bool,
    pub hud_visible: bool,
    /// A container is looked into, so the list shows.
    pub list_shown: bool,
}

/// What the list's input depends on outside the sim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Surroundings {
    pub walk_mode: bool,
    pub gameplay_input: bool,
    pub hud_visible: bool,
}

impl Surroundings {
    /// The list's context, with the open menu and the looked-into container `sim` holds.
    pub fn with(self, sim: &SimWorld) -> ListContext {
        ListContext {
            walk_mode: self.walk_mode,
            gameplay_input: self.gameplay_input,
            menu_open: sim.open_menu().is_some(),
            hud_visible: self.hud_visible,
            list_shown: sim.quick_loot_shown(),
        }
    }
}

/// Whether the list takes the inputs that move its selection and open the transfer screen: only
/// while it shows in walk-mode gameplay, with no menu over it and the HUD not hidden. `list_shown`
/// is the sim's: it ends the moment the crosshair leaves the container, so the list that is still
/// fading out takes no input. Assumption, unmeasured: the original's fading list takes none.
pub(super) fn list_takes_input(context: ListContext) -> bool {
    context.walk_mode
        && context.gameplay_input
        && !context.menu_open
        && context.hud_visible
        && context.list_shown
}

/// A key event as the window reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct KeyEvent {
    pub pressed: bool,
    pub repeat: bool,
    /// Made up by the platform across a focus change.
    pub synthetic: bool,
}

/// Whether an event of the transfer key opens the transfer screen: a fresh press, neither
/// repeated nor made up, while the list takes input and no body is carried (the same key throws a
/// carried body). Assumption, unmeasured, pending vanilla capture: the screen opens on the
/// press, not on the release.
pub(super) fn opens_transfer(event: KeyEvent, carrying: bool, list_takes_input: bool) -> bool {
    event.pressed && !event.repeat && !event.synthetic && !carrying && list_takes_input
}

/// The list's share of the mouse wheel: whole lines move its selection while it takes input.
#[derive(Debug, Default)]
pub(super) struct ListWheel {
    lines: WheelAccumulator,
}

impl ListWheel {
    /// Offers `lines` of wheel travel (positive away from the user) to the list. False, with the
    /// collected remainder forgotten, while the list does not take input: the wheel is not its.
    pub fn take(&mut self, lines: f32, list_takes_input: bool, sim: &mut SimWorld) -> bool {
        if !list_takes_input {
            self.lines.reset();
            return false;
        }
        if let Some(steps) = self.lines.push(lines) {
            sim.move_quick_loot_selection(selection_step(steps));
        }
        true
    }
}

/// The game's own wheel, which no menu took: `lines` of travel (positive away from the user) move
/// the list's selection while it takes input, else they go to `scroll_menu`, the menu list's
/// scroll.
pub(super) fn feed_wheel(
    wheel: &mut ListWheel,
    lines: f32,
    around: Surroundings,
    sim: &mut SimWorld,
    scroll_menu: impl FnOnce(f32),
) {
    let takes_input = list_takes_input(around.with(sim));
    if !wheel.take(lines, takes_input, sim) {
        scroll_menu(lines);
    }
}

/// Walk-mode play with the HUD shown, the surroundings in which the list takes input.
#[cfg(test)]
pub(super) const LIVE: Surroundings = Surroundings {
    walk_mode: true,
    gameplay_input: true,
    hud_visible: true,
};

#[cfg(test)]
mod tests {
    use winit::event::WindowEvent;

    use super::*;
    use crate::platform::window_routing::InputTarget;
    use crate::rendering::shot::replay::{MouseAction, inject_mouse};
    use crate::sim::menu::Menu;

    #[test]
    fn the_list_takes_input_only_in_gameplay_without_a_menu_or_a_hidden_hud() {
        let live = ListContext {
            walk_mode: true,
            gameplay_input: true,
            menu_open: false,
            hud_visible: true,
            list_shown: true,
        };
        assert!(list_takes_input(live));
        for context in [
            ListContext {
                walk_mode: false,
                ..live
            },
            ListContext {
                gameplay_input: false,
                ..live
            },
            ListContext {
                menu_open: true,
                ..live
            },
            ListContext {
                hud_visible: false,
                ..live
            },
            ListContext {
                list_shown: false,
                ..live
            },
        ] {
            assert!(!list_takes_input(context), "{context:?}");
        }
    }

    #[test]
    fn only_a_fresh_press_over_the_list_without_a_carried_body_opens_the_transfer_screen() {
        let press = KeyEvent {
            pressed: true,
            repeat: false,
            synthetic: false,
        };
        assert!(opens_transfer(press, false, true));
        for (event, case) in [
            (
                KeyEvent {
                    pressed: false,
                    ..press
                },
                "release",
            ),
            (
                KeyEvent {
                    repeat: true,
                    ..press
                },
                "repeat",
            ),
            (
                KeyEvent {
                    synthetic: true,
                    ..press
                },
                "synthetic",
            ),
        ] {
            assert!(!opens_transfer(event, false, true), "{case}");
        }
        assert!(!opens_transfer(press, true, true), "carrying");
        assert!(!opens_transfer(press, false, false), "no list");
    }

    #[test]
    fn the_transfer_key_is_the_pc_key_of_the_widgets_transfer_hint() {
        let movie = crate::ui_layout::test_support::movie_json(
            HUD_MOVIE,
            &serde_json::json!({ "literals": {
                (TRANSFER_KEYS.labels.path): { "values": ["$TestTake", TRANSFER_LABEL, "$TestOther"] },
                (TRANSFER_KEYS.pc_keys.path): { "values": ["E", "R", "Space"] },
            }}),
        );
        let layout = crate::ui_layout::test_support::layout_with_movie(HUD_MOVIE, &movie);

        assert_eq!(transfer_key_codes(&layout).unwrap(), [KeyCode::KeyR]);
    }

    /// The game in walk-mode play with the HUD shown: the open menu and the list are the sim's;
    /// the menu list's scroll is recorded.
    struct Gameplay {
        sim: SimWorld,
        wheel: ListWheel,
        menu_scrolled: Vec<f32>,
    }

    impl InputTarget for Gameplay {
        fn open_menu(&self) -> Option<Menu> {
            self.sim.open_menu()
        }

        fn handle_menu_event(&mut self, _menu: Menu, _event: &WindowEvent) -> bool {
            false
        }

        fn observe_pipboy_event(&mut self, _event: &WindowEvent) {}

        fn handle_pointer_moved(&mut self, _x: f64, _y: f64) {}

        fn handle_wheel(&mut self, lines: f32) {
            feed_wheel(&mut self.wheel, lines, LIVE, &mut self.sim, |lines| {
                self.menu_scrolled.push(lines);
            });
        }
    }

    #[test]
    fn replayed_wheel_notches_move_the_quick_loot_selection_down_and_back_up() {
        let mut game = Gameplay {
            sim: crate::sim::quick_loot::tests::world_looking_into_bin(),
            wheel: ListWheel::default(),
            menu_scrolled: Vec::new(),
        };
        let selected = |game: &Gameplay| game.sim.quick_loot().unwrap().selected;

        inject_mouse(&mut game, MouseAction::Wheel { lines: -1.0 });
        assert_eq!(selected(&game), 1, "a notch towards the user");
        inject_mouse(&mut game, MouseAction::Wheel { lines: 1.0 });
        assert_eq!(selected(&game), 0, "a notch away from the user");
        assert_eq!(game.menu_scrolled, [] as [f32; 0]);
    }

    #[test]
    fn wheel_notches_reaching_the_games_wheel_handler_move_the_selection_one_stack_per_notch() {
        let mut game = Gameplay {
            sim: crate::sim::quick_loot::tests::world_looking_into_three_stack_bin(),
            wheel: ListWheel::default(),
            menu_scrolled: Vec::new(),
        };

        for lines in [-1.0, -1.0, 1.0] {
            inject_mouse(&mut game, MouseAction::Wheel { lines });
        }

        assert_eq!(game.sim.quick_loot().unwrap().selected, 1);
        assert_eq!(game.menu_scrolled, [] as [f32; 0]);
    }

    #[test]
    fn the_wheel_scrolls_the_menu_list_while_the_quick_loot_list_takes_no_input() {
        let mut sim = crate::sim::quick_loot::tests::world_looking_into_bin();
        let mut wheel = ListWheel::default();
        let mut scrolled = Vec::new();
        let hidden_hud = Surroundings {
            hud_visible: false,
            ..LIVE
        };

        feed_wheel(&mut wheel, -1.0, hidden_hud, &mut sim, |lines| {
            scrolled.push(lines);
        });

        assert_eq!(scrolled, [-1.0]);
        assert_eq!(sim.quick_loot().unwrap().selected, 0);
    }

    #[test]
    fn the_wheel_is_not_the_lists_while_it_takes_no_input_and_its_remainder_is_dropped() {
        let mut sim = crate::sim::quick_loot::tests::world_looking_into_bin();
        let mut wheel = ListWheel::default();

        assert!(wheel.take(-0.5, true, &mut sim));
        assert!(!wheel.take(-0.5, false, &mut sim));
        assert!(wheel.take(-0.5, true, &mut sim));
        assert_eq!(sim.quick_loot().unwrap().selected, 0, "two halves apart");
    }
}
