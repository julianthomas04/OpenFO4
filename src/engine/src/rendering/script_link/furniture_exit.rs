//! The occupied furniture's side of the player's exit request: its behavior graph takes the
//! request event, and furniture that runs no graph plays its activation once instead.

use super::{LOG_TARGET, ScriptLink, animation_play};
use crate::rendering::animated_objects::{AnimatedObjects, GraphReply};
use crate::sim::refr_entity_id;

/// What the furniture made of the exit request.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FurnitureExit {
    /// Its behavior graph took the event; `time_left` is its single-play clip still to play.
    Driven { time_left: Option<f32> },
    /// It runs no behavior graph: its activation clip played once.
    Toggled,
    /// Its graph ignored or failed the event, or the activation failed; nothing else was tried.
    Faulted(String),
}

/// Sends the exit request `event` once to the behavior graph of the furniture `reference`; one
/// that runs no graph is activated once by `activator` instead.
pub(crate) fn exit_occupied_furniture(
    objects: &mut AnimatedObjects,
    scripts: &mut ScriptLink,
    reference: &str,
    event: &str,
    activator: Option<&str>,
) -> FurnitureExit {
    let entity = refr_entity_id(reference);
    match objects.send_event(entity, event) {
        GraphReply::Accepted { time_left } => {
            tracing::info!(
                target: LOG_TARGET,
                "exit request on {reference}: its behavior graph took {event}, {time_left:?} s of clip left"
            );
            scripts.animation_replaced(reference);
            animation_play::hand_over(objects, scripts);
            FurnitureExit::Driven { time_left }
        }
        GraphReply::NoGraph => match objects.toggle(entity, activator.map(str::to_owned)) {
            Ok(()) => {
                tracing::info!(
                    target: LOG_TARGET,
                    "exit request on {reference}: runs no behavior graph, toggled once"
                );
                scripts.animation_replaced(reference);
                FurnitureExit::Toggled
            }
            Err(error) => {
                tracing::warn!(target: LOG_TARGET, "exit request on {reference}: activation: {error}");
                FurnitureExit::Faulted(error.to_string())
            }
        },
        GraphReply::Ignored(reason) => {
            tracing::error!(
                target: LOG_TARGET,
                "exit request on {reference}: its behavior graph ignored {event} ({reason}); no fallback"
            );
            FurnitureExit::Faulted(reason.to_string())
        }
        GraphReply::Failed(reason) => {
            tracing::error!(
                target: LOG_TARGET,
                "exit request on {reference}: its behavior graph failed {event}: {reason}; no fallback"
            );
            FurnitureExit::Faulted(reason)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Cycle;
    use crate::anim::object_graph::test_support::POD_PROJECT;
    use crate::audio::test_support::SharedBuffer;
    use crate::rendering::animated_objects::tests::graphs::{
        POD, objects_with_a_failing_graph, pod_objects,
    };
    use crate::rendering::animated_objects::tests::{placed, rig};
    use crate::rendering::animated_objects::{DoorState, Settled};
    use crate::rendering::furniture_seat::EXIT_REQUEST_EVENT;
    use crate::rendering::script_link::PLAYER_REF;
    use crate::rendering::world_streamer::EnableOverlay;

    /// The event the test pod graph takes in its start state, and one it does not take there.
    const POD_GRAPH_ACCEPTED: &str = "Stage2";
    const POD_GRAPH_REFUSED: &str = "Stage1";
    const FAILING: &str = "narrow";
    const TICK_SECONDS: f32 = 0.1;
    const TICKS_TO_SETTLE: u32 = 100;

    fn exit_of(objects: &mut AnimatedObjects, key: &str, event: &str) -> (FurnitureExit, String) {
        let mut scripts = ScriptLink::off(EnableOverlay::default());
        let log = SharedBuffer::default();
        let guard = log.capture("info");
        let exit = exit_occupied_furniture(objects, &mut scripts, key, event, Some(PLAYER_REF));
        drop(guard);
        (exit, log.drain())
    }

    fn exit_pod(objects: &mut AnimatedObjects, event: &str) -> (FurnitureExit, String) {
        exit_of(objects, POD, event)
    }

    fn settled_after_the_clip(objects: &mut AnimatedObjects) -> Vec<Settled> {
        for _ in 0..TICKS_TO_SETTLE {
            objects.tick(TICK_SECONDS);
        }
        objects.take_settled()
    }

    #[test]
    fn furniture_without_a_graph_plays_its_activation_once_forward() {
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed(POD, &rig(&[("Open", Cycle::Clamp)]), true)]);

        let (exit, log) = exit_pod(&mut objects, POD_GRAPH_ACCEPTED);

        assert_eq!(exit, FurnitureExit::Toggled);
        assert_eq!(
            log.matches("runs no behavior graph, toggled once").count(),
            1,
            "{log}"
        );
        assert_eq!(
            settled_after_the_clip(&mut objects),
            [Settled {
                key: POD.to_owned(),
                state: DoorState::Open,
                cause: Some(PLAYER_REF.to_owned()),
            }]
        );
    }

    #[test]
    fn a_graph_that_takes_the_event_drives_the_exit_and_nothing_is_toggled() {
        let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

        let (exit, log) = exit_pod(&mut objects, POD_GRAPH_ACCEPTED);

        assert!(matches!(exit, FurnitureExit::Driven { .. }), "{exit:?}");
        assert!(!log.contains("toggled"), "{log}");
        assert!(!log.contains("activation"), "{log}");
        assert_eq!(settled_after_the_clip(&mut objects), []);
    }

    #[test]
    fn a_graph_that_refuses_the_event_is_a_fault_and_no_toggle_runs() {
        let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

        let (exit, log) = exit_pod(&mut objects, POD_GRAPH_REFUSED);

        assert!(matches!(exit, FurnitureExit::Faulted(_)), "{exit:?}");
        assert_eq!(
            log.matches(&format!(
                "exit request on {POD}: its behavior graph ignored {POD_GRAPH_REFUSED}"
            ))
            .count(),
            1,
            "{log}"
        );
        assert!(!log.contains("toggled"), "{log}");
        assert!(!log.contains("activation"), "{log}");
        assert_eq!(settled_after_the_clip(&mut objects), []);
    }

    #[test]
    fn a_graph_that_fails_the_event_is_a_fault_and_no_toggle_runs() {
        let (_root, mut objects) = objects_with_a_failing_graph(FAILING);

        let (exit, log) = exit_of(&mut objects, FAILING, POD_GRAPH_ACCEPTED);

        assert!(matches!(exit, FurnitureExit::Faulted(_)), "{exit:?}");
        assert_eq!(
            log.matches(&format!(
                "exit request on {FAILING}: its behavior graph failed {POD_GRAPH_ACCEPTED}"
            ))
            .count(),
            1,
            "{log}"
        );
        assert!(!log.contains("toggled"), "{log}");
        assert!(!log.contains("activation"), "{log}");
        assert_eq!(settled_after_the_clip(&mut objects), []);
    }

    /// A pin, and a weak one: the seat's exit request is an event the synthetic pod graph refuses,
    /// so the pod is not toggled. It fails only if the constant's value becomes one of the events
    /// that graph takes; it says nothing about the real pod graph.
    #[test]
    fn pin_a_synthetic_allow_listed_pod_graph_refuses_the_seats_exit_event_and_is_not_toggled() {
        let (_root, mut objects) = pod_objects(&[POD_PROJECT]);

        let (exit, log) = exit_pod(&mut objects, EXIT_REQUEST_EVENT);

        assert!(matches!(exit, FurnitureExit::Faulted(_)), "{exit:?}");
        assert_eq!(
            log.matches(&format!(
                "exit request on {POD}: its behavior graph ignored {EXIT_REQUEST_EVENT}"
            ))
            .count(),
            1,
            "{log}"
        );
        assert!(!log.contains("toggled"), "{log}");
        assert_eq!(settled_after_the_clip(&mut objects), []);
    }
}
