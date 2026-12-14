//! Which menu holds the player, if any, and whether it stops the world.

/// A menu that takes the player's input while it is open. Each menu chooses whether the world
/// stands still behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    PipBoy,
    /// The container transfer screen.
    Container,
}

impl Menu {
    /// Whether the simulation, the world clock and the render-side world clocks stand still
    /// while the menu is open.
    pub fn pauses_world(self) -> bool {
        match self {
            Menu::PipBoy => true,
            Menu::Container => super::container_menu::PAUSES_WORLD,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_menu_says_whether_it_stops_the_world() {
        assert!(Menu::PipBoy.pauses_world());
        assert_eq!(
            Menu::Container.pauses_world(),
            super::super::container_menu::PAUSES_WORLD
        );
    }
}
