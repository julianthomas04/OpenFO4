//! `SetOpen` on the engine's animated doors: the door heads for the state the script asks for,
//! and a door already there or on its way there is left alone.

use crate::rendering::State;
use crate::rendering::animated_objects::{ActivationError, AnimatedObjects};
use crate::sim::refr_entity_id;

use super::LOG_TARGET;
use super::animation_waits::AnimationWaits;

impl State {
    pub(super) fn apply_script_door_target(&mut self, reference: &str, open: bool) {
        if let Err(error) = set_door_target(
            &mut self.animated_objects,
            &mut self.scripts.animation_waits,
            reference,
            open,
        ) {
            tracing::warn!(target: LOG_TARGET, "SetOpen({open}) on {reference}: {error}");
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum SetOpenError {
    #[error("not a resident animated door")]
    NotAnimatedDoor,
    #[error(transparent)]
    Motion(#[from] ActivationError),
}

fn set_door_target(
    objects: &mut AnimatedObjects,
    waits: &mut AnimationWaits,
    reference: &str,
    open: bool,
) -> Result<bool, SetOpenError> {
    let entity = refr_entity_id(reference);
    if objects.door(entity).is_none() {
        return Err(SetOpenError::NotAnimatedDoor);
    }
    let moved = objects.move_to(entity, open)?;
    if moved {
        waits.replaced(reference);
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Cycle;
    use crate::papyrus::{HostIdentity, LatentToken, ScriptEffect};
    use crate::rendering::animated_objects::tests::{placed, rig};
    use crate::rendering::animated_objects::{ActivatorKind, AnimatedObjectEvent, DoorState};
    use crate::rendering::script_link::animation_waits::WaitStart;
    use crate::rendering::script_link::{EngineAction, ScriptLink};
    use crate::rendering::world_streamer::EnableOverlay;

    const DOOR: &str = "0A6C08:Fallout4.esm";

    fn objects() -> AnimatedObjects {
        let rig = rig(&[("Open", Cycle::Clamp), ("Close", Cycle::Clamp)]);
        let mut door = placed(DOOR, &rig, true);
        let AnimatedObjectEvent::Added(placement) = &mut door else {
            panic!("expected a door placement");
        };
        placement.kind = ActivatorKind::Door { name: None };
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![door, placed("switch", &rig, true)]);
        objects
    }

    /// Advances the clips by steps frames of 0.1 s.
    fn tick_frames(objects: &mut AnimatedObjects, steps: u32) {
        for _ in 0..steps {
            objects.tick(0.1);
        }
    }

    #[test]
    fn set_open_effect_dispatches_a_door_target_action() {
        let mut link = ScriptLink::off(EnableOverlay::default());
        let effects = [true, false].map(|open| ScriptEffect::SetOpen {
            target: HostIdentity {
                host_id: None,
                key: DOOR.to_owned(),
            },
            open,
        });

        assert_eq!(
            link.apply(effects.to_vec()),
            [true, false].map(|open| EngineAction::SetOpen {
                reference: DOOR.to_owned(),
                open
            })
        );
    }

    #[test]
    fn door_targets_are_idempotent_in_motion_and_at_rest() {
        let mut objects = objects();
        let mut waits = AnimationWaits::default();
        assert!(!set_door_target(&mut objects, &mut waits, DOOR, false).unwrap());
        assert!(set_door_target(&mut objects, &mut waits, DOOR, true).unwrap());
        tick_frames(&mut objects, 3);
        assert!(!set_door_target(&mut objects, &mut waits, DOOR, true).unwrap());
        assert!(objects.is_playing(refr_entity_id(DOOR)));
        tick_frames(&mut objects, 15);
        let opened = objects.take_settled();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].state, DoorState::Open);
        assert_eq!(opened[0].cause, None);

        assert!(!set_door_target(&mut objects, &mut waits, DOOR, true).unwrap());
        assert!(!objects.is_playing(refr_entity_id(DOOR)));
        assert!(set_door_target(&mut objects, &mut waits, DOOR, false).unwrap());
        tick_frames(&mut objects, 15);
        let closed = objects.take_settled();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].state, DoorState::Closed);
        assert_eq!(closed[0].cause, None);
    }

    #[test]
    fn set_open_rejects_non_doors_and_absent_refs() {
        let mut objects = objects();
        let mut waits = AnimationWaits::default();
        for reference in ["switch", "missing"] {
            assert!(matches!(
                set_door_target(&mut objects, &mut waits, reference, true),
                Err(SetOpenError::NotAnimatedDoor)
            ));
            assert!(!objects.is_playing(refr_entity_id(reference)));
        }
    }

    #[test]
    fn changing_door_target_cancels_playing_animation_wait_but_not_queued_wait() {
        let mut objects = objects();
        let mut waits = AnimationWaits::default();
        let queued = LatentToken(1);
        waits.begin(queued, DOOR, "Open", "Done", "Door.OnActivate");
        assert!(set_door_target(&mut objects, &mut waits, DOOR, true).unwrap());
        assert_eq!(waits.take_completed(), Vec::new());

        waits.started(
            queued,
            WaitStart::Playing {
                clip_length: Some(1.0),
            },
        );
        assert!(!set_door_target(&mut objects, &mut waits, DOOR, true).unwrap());
        assert_eq!(waits.take_completed(), Vec::new());

        assert!(set_door_target(&mut objects, &mut waits, DOOR, false).unwrap());
        assert_eq!(waits.take_completed(), [(queued, false)]);
    }

    #[test]
    fn changing_target_cancels_started_wait_but_preserves_simultaneously_queued_wait() {
        let mut objects = objects();
        let mut waits = AnimationWaits::default();
        let started = LatentToken(1);
        let queued = LatentToken(2);
        let other = LatentToken(3);
        waits.begin(started, DOOR, "Open", "Done", "Door.OnActivate");
        waits.started(
            started,
            WaitStart::Playing {
                clip_length: Some(1.0),
            },
        );
        waits.begin(queued, DOOR, "Open", "Done", "Door.OnActivate");
        waits.begin(other, "switch", "Open", "Done", "Switch.OnActivate");
        waits.started(
            other,
            WaitStart::Playing {
                clip_length: Some(1.0),
            },
        );

        assert!(set_door_target(&mut objects, &mut waits, DOOR, true).unwrap());
        assert_eq!(waits.take_completed(), [(started, false)]);
        assert!(waits.is_waiting(queued));
        assert!(waits.is_waiting(other));
        waits.started(
            queued,
            WaitStart::Playing {
                clip_length: Some(1.0),
            },
        );
        waits.marker(DOOR, "Done");
        assert_eq!(waits.take_completed(), [(queued, true)]);
    }
}
