//! What the object under the crosshair does when activated.

use thiserror::Error;

use crate::sim::{EntityId, refr_entity_id};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Activation {
    /// A load door: enter its destination.
    Teleport,
    /// A placed container: look into it.
    Container(EntityId),
    /// An animated object: toggle its open/close (or on/off) clip.
    Animate(EntityId),
}

/// What activating `ref_id` does. A load door wins over everything: it must teleport, not swing.
/// A container wins over animation: its lid does not open on activation, the quick-loot list
/// shows. Only the closures of the checks reached run.
pub(super) fn resolve(
    ref_id: &str,
    is_load_door: impl FnOnce(&str) -> bool,
    is_container: impl FnOnce(EntityId) -> bool,
    is_animated: impl FnOnce(EntityId) -> bool,
) -> Option<Activation> {
    if is_load_door(ref_id) {
        return Some(Activation::Teleport);
    }
    let entity = refr_entity_id(ref_id);
    if is_container(entity) {
        return Some(Activation::Container(entity));
    }
    is_animated(entity).then_some(Activation::Animate(entity))
}

/// Why a teleport request was not queued.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(super) enum TeleportRefusal {
    #[error("a loading screen is up")]
    TransitionActive,
    #[error("the player is not spawned yet")]
    PlayerNotSpawned,
    #[error("another teleport is already pending")]
    TeleportPending,
    #[error("ref {0} is not a load door")]
    UnknownSource(String),
}

/// Whether a teleport request may be queued now. A running load comes first: whatever else is
/// the case, the request is stale. Spawning is checked next, since a request made while the
/// player is still loading in is stale whatever else is queued.
pub(super) fn teleport_gate(
    transition_active: bool,
    player_spawned: bool,
    teleport_pending: bool,
) -> Result<(), TeleportRefusal> {
    if transition_active {
        return Err(TeleportRefusal::TransitionActive);
    }
    if !player_spawned {
        return Err(TeleportRefusal::PlayerNotSpawned);
    }
    if teleport_pending {
        return Err(TeleportRefusal::TeleportPending);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REF: &str = "0A0001:Test.esm";
    const NEVER: fn(EntityId) -> bool = |_| panic!("a check that is outranked ran");

    #[test]
    fn a_load_door_is_entered_whatever_else_the_ref_is() {
        assert_eq!(
            resolve(REF, |_| true, NEVER, NEVER),
            Some(Activation::Teleport)
        );
    }

    #[test]
    fn a_container_is_looked_into_even_when_its_model_animates() {
        assert_eq!(
            resolve(REF, |_| false, |_| true, NEVER),
            Some(Activation::Container(refr_entity_id(REF)))
        );
    }

    #[test]
    fn an_animated_object_that_is_no_container_toggles_and_anything_else_does_nothing() {
        assert_eq!(
            resolve(REF, |_| false, |_| false, |_| true),
            Some(Activation::Animate(refr_entity_id(REF)))
        );
        assert_eq!(resolve(REF, |_| false, |_| false, |_| false), None);
    }

    #[test]
    fn the_checks_see_the_entity_of_the_ref() {
        let entity = refr_entity_id(REF);
        assert_eq!(
            resolve(REF, |_| false, |seen| seen == entity, NEVER),
            Some(Activation::Container(entity))
        );
    }

    #[test]
    fn spawned_player_without_pending_teleport_may_teleport() {
        assert_eq!(teleport_gate(false, true, false), Ok(()));
    }

    #[test]
    fn unspawned_player_is_refused() {
        assert_eq!(
            teleport_gate(false, false, false),
            Err(TeleportRefusal::PlayerNotSpawned)
        );
    }

    #[test]
    fn pending_teleport_blocks_a_second_request() {
        assert_eq!(
            teleport_gate(false, true, true),
            Err(TeleportRefusal::TeleportPending)
        );
    }

    #[test]
    fn unspawned_player_is_reported_before_a_pending_teleport() {
        assert_eq!(
            teleport_gate(false, false, true),
            Err(TeleportRefusal::PlayerNotSpawned)
        );
    }

    #[test]
    fn a_running_load_refuses_the_request_even_for_a_spawned_player() {
        assert_eq!(
            teleport_gate(true, true, false),
            Err(TeleportRefusal::TransitionActive)
        );
    }

    #[test]
    fn a_running_load_is_reported_before_every_other_reason() {
        for (spawned, pending) in [(false, false), (false, true), (true, true)] {
            assert_eq!(
                teleport_gate(true, spawned, pending),
                Err(TeleportRefusal::TransitionActive),
                "spawned {spawned}, pending {pending}"
            );
        }
    }
}
