//! What the object under the crosshair does when activated.

use thiserror::Error;

use super::animated_objects::{ActivationError, AnimatedObjects};
use super::script_link::PLAYER_REF;
use super::script_link::ScriptLink;
use crate::sim::{EntityId, refr_entity_id};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Activation {
    /// A load door: enter its destination.
    Teleport,
    /// A placed container: look into it.
    Container(EntityId),
    /// Furniture whose seating is built, activated by the player: they sit in it or ask to leave.
    Furniture,
    /// An animated object: toggle its open/close (or on/off) clip.
    Animate(EntityId),
}

/// Whether an activation may seat its activator in furniture whose seating is built.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum FurnitureUse {
    /// The player activates: built furniture seats them.
    Seats,
    /// Anyone else activates, or the seating was refused: the activation is the one it was
    /// before furniture seating existed.
    AsBefore,
}

impl FurnitureUse {
    pub(super) fn of_activator(activator: Option<&str>) -> Self {
        if activator.is_some_and(|key| key.eq_ignore_ascii_case(PLAYER_REF)) {
            Self::Seats
        } else {
            Self::AsBefore
        }
    }
}

/// What activating `ref_id` does. A load door wins over everything: it must teleport, not swing.
/// A container wins over animation: its lid does not open on activation, the quick-loot list
/// shows. Built furniture the activation may seat in wins over animation: the furniture decides
/// whether the player sits or its clip plays. Only the closures of the checks reached run.
pub(super) fn resolve(
    ref_id: &str,
    furniture_use: FurnitureUse,
    is_load_door: impl FnOnce(&str) -> bool,
    is_container: impl FnOnce(EntityId) -> bool,
    is_built_furniture: impl FnOnce(&str) -> bool,
    is_animated: impl FnOnce(EntityId) -> bool,
) -> Option<Activation> {
    if is_load_door(ref_id) {
        return Some(Activation::Teleport);
    }
    let entity = refr_entity_id(ref_id);
    if is_container(entity) {
        return Some(Activation::Container(entity));
    }
    if furniture_use == FurnitureUse::Seats && is_built_furniture(ref_id) {
        return Some(Activation::Furniture);
    }
    is_animated(entity).then_some(Activation::Animate(entity))
}

/// Toggles the open/close clip of the animated object key. A toggle that started replaces what
/// the scripts waited on for the object; a refused one leaves their waits as they are.
pub(super) fn toggle(
    animated: &mut AnimatedObjects,
    scripts: &mut ScriptLink,
    key: &str,
    entity: EntityId,
    cause: Option<String>,
) {
    if try_toggle(animated, entity, cause) {
        scripts.animation_replaced(key);
    }
}

/// Toggles an animated object's open/close clip; whether it started. An object whose graph owns
/// its animation refuses on every press, whatever it is: only events move its graph. That is
/// logged at debug; every other refusal is a fault and warned about.
fn try_toggle(animated: &mut AnimatedObjects, entity: EntityId, cause: Option<String>) -> bool {
    match animated.toggle(entity, cause) {
        Ok(()) => true,
        Err(error @ ActivationError::OwnedByGraph { .. }) => {
            tracing::debug!("activation: {error}");
            false
        }
        Err(error) => {
            tracing::warn!("activation: {error}");
            false
        }
    }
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
    const NEVER_BY_KEY: fn(&str) -> bool = |_| panic!("a check that is outranked ran");

    #[test]
    fn a_load_door_is_entered_whatever_else_the_ref_is() {
        assert_eq!(
            resolve(
                REF,
                FurnitureUse::Seats,
                |_| true,
                NEVER,
                NEVER_BY_KEY,
                NEVER
            ),
            Some(Activation::Teleport)
        );
    }

    #[test]
    fn a_container_is_looked_into_even_when_its_model_animates() {
        assert_eq!(
            resolve(
                REF,
                FurnitureUse::Seats,
                |_| false,
                |_| true,
                NEVER_BY_KEY,
                NEVER
            ),
            Some(Activation::Container(refr_entity_id(REF)))
        );
    }

    #[test]
    fn an_animated_object_that_is_no_container_toggles_and_anything_else_does_nothing() {
        for furniture_use in [FurnitureUse::Seats, FurnitureUse::AsBefore] {
            assert_eq!(
                resolve(
                    REF,
                    furniture_use,
                    |_| false,
                    |_| false,
                    |_| false,
                    |_| true
                ),
                Some(Activation::Animate(refr_entity_id(REF)))
            );
            assert_eq!(
                resolve(
                    REF,
                    furniture_use,
                    |_| false,
                    |_| false,
                    |_| false,
                    |_| false
                ),
                None
            );
        }
    }

    #[test]
    fn the_checks_see_the_entity_of_the_ref() {
        let entity = refr_entity_id(REF);
        assert_eq!(
            resolve(
                REF,
                FurnitureUse::Seats,
                |_| false,
                |seen| seen == entity,
                NEVER_BY_KEY,
                NEVER
            ),
            Some(Activation::Container(entity))
        );
    }

    mod graph_owned_toggle {
        use std::sync::Arc;

        use super::*;
        use crate::anim::object_graph::ObjectGraphs;
        use crate::anim::object_graph::test_support::{POD_PROJECT, write_pod_unit};
        use crate::audio::test_support::SharedBuffer;
        use crate::rendering::animated_objects::ActivatorKind;
        use crate::rendering::animated_objects::tests::graphs::placed_pod_as;

        const KEY: &str = "091A49:Fallout4.esm";

        /// What one activation of an object of `kind` running the pod graph logs, at debug and
        /// up, and whether it started a clip. Without the unit on disk the graph is unavailable.
        fn activation_log(kind: ActivatorKind, with_unit: bool) -> (bool, String) {
            let root = tempfile::tempdir().unwrap();
            if with_unit {
                write_pod_unit(root.path());
            }
            let mut objects =
                AnimatedObjects::with_graphs(ObjectGraphs::new(root.path().to_str().unwrap()));
            objects.apply_events(vec![placed_pod_as(KEY, Some(POD_PROJECT.to_owned()), kind)]);
            let log = SharedBuffer::default();
            let guard = log.capture("debug");

            let toggled = try_toggle(&mut objects, refr_entity_id(KEY), Some("player".to_owned()));

            drop(guard);
            (toggled, log.drain())
        }

        #[test]
        fn an_object_a_graph_owns_logs_its_refused_toggle_once_at_debug_with_the_graph_whatever_it_is()
         {
            for kind in [
                ActivatorKind::Other,
                ActivatorKind::Door { name: None },
                ActivatorKind::Door {
                    name: Some(Arc::from("Door")),
                },
            ] {
                let (toggled, log) = activation_log(kind.clone(), true);

                assert!(!toggled, "{kind:?}");
                let lines: Vec<&str> = log.lines().collect();
                assert_eq!(lines.len(), 1, "{kind:?}: {log}");
                assert!(
                    lines[0].trim_start().starts_with("DEBUG"),
                    "{kind:?}: {log}"
                );
                assert!(
                    lines[0].contains(KEY) && lines[0].contains(POD_PROJECT),
                    "{kind:?}: {log}"
                );
            }
        }

        #[test]
        fn an_object_whose_graph_is_unavailable_warns_about_its_refused_toggle() {
            let (toggled, log) = activation_log(ActivatorKind::Other, false);

            assert!(!toggled);
            assert!(
                log.lines().any(|line| line.trim_start().starts_with("WARN")
                    && line.contains("is unavailable")
                    && line.contains(POD_PROJECT)),
                "{log}"
            );
        }
    }

    #[test]
    fn the_player_activating_built_furniture_sits_in_it_even_when_its_model_animates() {
        assert_eq!(
            resolve(
                REF,
                FurnitureUse::of_activator(Some(PLAYER_REF)),
                |_| false,
                |_| false,
                |seen| seen == REF,
                NEVER
            ),
            Some(Activation::Furniture)
        );
    }

    #[test]
    fn a_non_player_activator_of_built_furniture_keeps_the_animation() {
        for activator in [Some("0A0002:Test.esm"), None] {
            assert_eq!(
                resolve(
                    REF,
                    FurnitureUse::of_activator(activator),
                    |_| false,
                    |_| false,
                    NEVER_BY_KEY,
                    |_| true
                ),
                Some(Activation::Animate(refr_entity_id(REF))),
                "{activator:?}"
            );
        }
    }

    #[test]
    fn the_player_activating_furniture_that_is_not_built_keeps_the_animation() {
        assert_eq!(
            resolve(
                REF,
                FurnitureUse::Seats,
                |_| false,
                |_| false,
                |_| false,
                |_| true
            ),
            Some(Activation::Animate(refr_entity_id(REF)))
        );
    }

    #[test]
    fn only_the_player_activator_seats_whatever_the_case_of_its_key() {
        assert_eq!(
            FurnitureUse::of_activator(Some(PLAYER_REF)),
            FurnitureUse::Seats
        );
        assert_eq!(
            FurnitureUse::of_activator(Some(&PLAYER_REF.to_ascii_lowercase())),
            FurnitureUse::Seats
        );
        assert_eq!(
            FurnitureUse::of_activator(Some("0A0002:Test.esm")),
            FurnitureUse::AsBefore
        );
        assert_eq!(FurnitureUse::of_activator(None), FurnitureUse::AsBefore);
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
