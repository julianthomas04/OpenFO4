//! Which load waits for a debug start: one before the world was first revealed, never a later one
//! such as a load through a door.

/// Whether the debug start asks the load to wait for it to seat the player.
#[derive(Debug, Default)]
pub struct StartArming {
    armed: bool,
}

impl StartArming {
    /// The debug start began. A start with no leading command to run arms nothing.
    pub fn begin(&mut self, leading_unrun: bool) {
        self.armed = leading_unrun;
    }

    /// Whether the running load is armed; none is once the world has been revealed.
    pub fn armed_in(&self, world_revealed: bool) -> bool {
        self.armed && !world_revealed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begun(leading_unrun: bool) -> StartArming {
        let mut arming = StartArming::default();
        arming.begin(leading_unrun);
        arming
    }

    #[test]
    fn a_start_with_leading_commands_unrun_arms_a_load_before_the_first_reveal() {
        assert!(begun(true).armed_in(false));
    }

    #[test]
    fn a_start_with_no_leading_command_unrun_arms_nothing() {
        assert!(!begun(false).armed_in(false));
    }

    #[test]
    fn no_load_is_armed_without_a_debug_start() {
        assert!(!StartArming::default().armed_in(false));
    }

    #[test]
    fn no_load_is_armed_once_the_world_has_been_revealed() {
        assert!(!begun(true).armed_in(true));
    }
}
