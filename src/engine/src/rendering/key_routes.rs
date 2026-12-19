//! Which part of the game a key press reaches first where two of them name the same key: the
//! open container screen before anything else, the Pip-Boy's open keys only while no menu is
//! open, and the transfer key before the throw key it shares.

use super::pipboy::input::OpenKey;
use crate::sim::menu::Menu;

/// Where a key goes before the world's own keys see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuRoute {
    /// The container screen is open and takes every key, the Pip-Boy's open keys too.
    ContainerScreen,
    OpenPipBoy(OpenKey),
}

/// The route of a key for the open menu and the Pip-Boy open key it is, if any; `None` leaves
/// the key to the world. A Pip-Boy open key opens nothing while a menu is open.
pub(super) fn menu_route(
    open_menu: Option<Menu>,
    pipboy_key: Option<OpenKey>,
) -> Option<MenuRoute> {
    match open_menu {
        Some(Menu::Container) => Some(MenuRoute::ContainerScreen),
        Some(Menu::PipBoy) => None,
        None => pipboy_key.map(MenuRoute::OpenPipBoy),
    }
}

/// Whether the walk keys follow the keyboard through the open menu: any menu takes the keys, so a
/// walk key let go meanwhile would otherwise stay held, and the player would walk off once the
/// menu is gone (the Pip-Boy does the same for its arm; see `track_walk_key`).
pub(super) fn menu_keeps_walk_keys_current(open_menu: Option<Menu>) -> bool {
    open_menu.is_some()
}

/// What a key that may open the transfer screen or throw a carried body does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TransferOrThrow {
    OpenTransfer,
    Throw,
}

/// The transfer key opens the transfer screen when its press does (see
/// `quick_loot_input::opens_transfer`: the list shows and nothing is carried); otherwise the
/// throw key throws. `None` for a key that is neither.
pub(super) fn transfer_or_throw(
    transfer_key: bool,
    opens_transfer: bool,
    throw_key: bool,
) -> Option<TransferOrThrow> {
    if transfer_key && opens_transfer {
        Some(TransferOrThrow::OpenTransfer)
    } else if throw_key {
        Some(TransferOrThrow::Throw)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_open_menu_keeps_the_walk_keys_current_and_no_menu_leaves_them_to_the_world() {
        assert!(menu_keeps_walk_keys_current(Some(Menu::PipBoy)));
        assert!(menu_keeps_walk_keys_current(Some(Menu::Container)));
        assert!(!menu_keeps_walk_keys_current(None));
    }

    #[test]
    fn the_open_container_screen_takes_the_pipboy_key_so_tab_never_opens_the_pipboy() {
        assert_eq!(
            menu_route(Some(Menu::Container), Some(OpenKey::Last)),
            Some(MenuRoute::ContainerScreen)
        );
        assert_eq!(
            menu_route(None, Some(OpenKey::Last)),
            Some(MenuRoute::OpenPipBoy(OpenKey::Last))
        );
    }

    #[test]
    fn over_the_open_pipboy_an_open_key_opens_nothing() {
        assert_eq!(menu_route(Some(Menu::PipBoy), Some(OpenKey::Last)), None);
        assert_eq!(menu_route(None, None), None);
    }

    #[test]
    fn the_shared_key_opens_the_transfer_screen_before_it_throws() {
        assert_eq!(
            transfer_or_throw(true, true, true),
            Some(TransferOrThrow::OpenTransfer)
        );
        assert_eq!(
            transfer_or_throw(true, false, true),
            Some(TransferOrThrow::Throw),
            "carrying, or no list shown"
        );
        assert_eq!(transfer_or_throw(true, false, false), None);
        assert_eq!(transfer_or_throw(false, true, false), None);
    }
}
