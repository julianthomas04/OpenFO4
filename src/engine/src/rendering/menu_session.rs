//! The renderer's side of a menu over the world: while one is open it owns the mouse and the
//! keyboard, and closing the last one gives back the mouse capture the player had.

use crate::sim::menu::Menu;

/// What opening or closing a menu asks of the renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuChange {
    /// A menu opened over the world: free the mouse and let go of the keys the player holds.
    Opened,
    /// The last menu closed: capture the mouse again if it was captured before the menu opened.
    Closed { restore_capture: bool },
}

/// Follows the menu the simulation reports open, frame by frame.
#[derive(Debug, Default)]
pub struct MenuSession {
    open: Option<Menu>,
    capture_before: bool,
}

impl MenuSession {
    /// Takes the menu open this frame; `mouse_captured` is the capture as it is now. A switch from
    /// one menu straight to another changes nothing: the mouse stays free.
    pub fn sync(&mut self, open: Option<Menu>, mouse_captured: bool) -> Option<MenuChange> {
        match (std::mem::replace(&mut self.open, open), open) {
            (None, Some(_)) => {
                self.capture_before = mouse_captured;
                Some(MenuChange::Opened)
            }
            (Some(_), None) => Some(MenuChange::Closed {
                restore_capture: self.capture_before,
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_frees_the_mouse_and_closing_restores_the_capture_from_before() {
        for captured in [true, false] {
            let mut session = MenuSession::default();
            assert_eq!(
                session.sync(Some(Menu::PipBoy), captured),
                Some(MenuChange::Opened)
            );
            assert_eq!(
                session.sync(None, !captured),
                Some(MenuChange::Closed {
                    restore_capture: captured
                })
            );
        }
    }

    #[test]
    fn a_menu_that_stays_open_or_stays_closed_changes_nothing() {
        let mut session = MenuSession::default();
        assert_eq!(session.sync(None, true), None);
        session.sync(Some(Menu::PipBoy), true);
        assert_eq!(session.sync(Some(Menu::PipBoy), false), None);
    }
}
