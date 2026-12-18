//! What the controls a script switched off (`InputEnableLayer`) take away from the player's input.
//! A control without an entry here keeps its state in `State::disabled_controls` and changes
//! nothing.

use glam::Vec2;

use super::pipboy::input::OpenKey;
use crate::papyrus::{ControlSet, PlayerControl};
use crate::sim::PlayerInput;

/// `input` as the sim may see it: the walk, jump, sprint and sneak the player may still do.
/// Movement also takes the jump with it, as `EnableMovement` of the layer does in the original
/// (<https://falloutck.uesp.net/wiki/EnableMovement_-_InputEnableLayer>).
pub(super) fn permitted_player_input(input: PlayerInput, disabled: ControlSet) -> PlayerInput {
    let off = |control| disabled.contains(control);
    PlayerInput {
        move_dir: if off(PlayerControl::Movement) {
            Vec2::ZERO
        } else {
            input.move_dir
        },
        jump: input.jump && !off(PlayerControl::Movement) && !off(PlayerControl::Jumping),
        sprint: input.sprint && !off(PlayerControl::Sprinting) && !off(PlayerControl::Running),
        crouch: input.crouch && !off(PlayerControl::Sneaking),
        ..input
    }
}

/// Whether mouse motion may turn the camera.
pub(super) fn looking_allowed(disabled: ControlSet) -> bool {
    !disabled.contains(PlayerControl::Looking)
}

/// Whether the activate key may act.
pub(super) fn activating_allowed(disabled: ControlSet) -> bool {
    !disabled.contains(PlayerControl::Activate)
}

/// Whether the Pip-Boy may open for `key`: the menu control covers every key, the journal tabs
/// the keys that open a page directly.
pub(super) fn pipboy_open_allowed(disabled: ControlSet, key: OpenKey) -> bool {
    let page_key = matches!(key, OpenKey::Page(_));
    !(disabled.contains(PlayerControl::Menu)
        || (page_key && disabled.contains(PlayerControl::JournalTabs)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::pipboy::nav::Page;

    fn walking() -> PlayerInput {
        PlayerInput {
            move_dir: Vec2::Y,
            yaw: 1.0,
            pitch: 0.5,
            spin: 1,
            jump: true,
            sprint: true,
            crouch: true,
        }
    }

    fn off(controls: &[PlayerControl]) -> ControlSet {
        ControlSet::of(controls.iter().copied())
    }

    #[test]
    fn nothing_switched_off_leaves_the_input_alone() {
        let input = permitted_player_input(walking(), ControlSet::NONE);

        assert_eq!(input.move_dir, Vec2::Y);
        assert!(input.jump && input.sprint && input.crouch);
    }

    #[test]
    fn movement_off_stops_the_walk_and_the_jump_but_not_the_view() {
        let input = permitted_player_input(walking(), off(&[PlayerControl::Movement]));

        assert_eq!(input.move_dir, Vec2::ZERO);
        assert!(!input.jump);
        assert_eq!((input.yaw, input.pitch, input.spin), (1.0, 0.5, 1));
    }

    #[test]
    fn jump_sprint_and_sneak_each_follow_their_own_control() {
        let jumping = permitted_player_input(walking(), off(&[PlayerControl::Jumping]));
        assert!(!jumping.jump && jumping.sprint && jumping.crouch);
        assert_eq!(jumping.move_dir, Vec2::Y);

        for control in [PlayerControl::Sprinting, PlayerControl::Running] {
            let sprinting = permitted_player_input(walking(), off(&[control]));
            assert!(
                sprinting.jump && !sprinting.sprint && sprinting.crouch,
                "{control:?}"
            );
        }

        let sneaking = permitted_player_input(walking(), off(&[PlayerControl::Sneaking]));
        assert!(sneaking.jump && sneaking.sprint && !sneaking.crouch);
    }

    #[test]
    fn looking_and_activating_follow_their_own_control() {
        assert!(looking_allowed(off(&[PlayerControl::Activate])));
        assert!(!looking_allowed(off(&[PlayerControl::Looking])));
        assert!(activating_allowed(off(&[PlayerControl::Looking])));
        assert!(!activating_allowed(off(&[PlayerControl::Activate])));
    }

    #[test]
    fn the_menu_control_blocks_every_pipboy_key_and_the_journal_tabs_the_page_keys() {
        let page = OpenKey::Page(Page::Data);

        assert!(pipboy_open_allowed(ControlSet::NONE, page));
        assert!(!pipboy_open_allowed(off(&[PlayerControl::Menu]), page));
        assert!(!pipboy_open_allowed(
            off(&[PlayerControl::Menu]),
            OpenKey::Last
        ));
        assert!(!pipboy_open_allowed(
            off(&[PlayerControl::JournalTabs]),
            page
        ));
        assert!(pipboy_open_allowed(
            off(&[PlayerControl::JournalTabs]),
            OpenKey::Last
        ));
    }
}
