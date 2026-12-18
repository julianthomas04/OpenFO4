//! A script's `PlayAnimation` and `PlayAnimationAndWait` meeting the animated objects: an object
//! that runs a behavior graph takes the name as a graph event, any other object plays the clip of
//! that name. Each way tells the waiting script how it went.

use super::{LOG_TARGET, ScriptLink};
use crate::papyrus::LatentToken;
use crate::rendering::animated_objects::{AnimatedObjects, GraphReply, PlayedClip};
use crate::sim::refr_entity_id;

/// The wait a `PlayAnimationAndWait` registered: its token and the event it waits for.
pub(crate) struct AwaitedEvent<'a> {
    pub token: LatentToken,
    pub event: &'a str,
}

/// Plays `name` on `reference` for a script: as a graph event when the object runs a graph, else
/// as the clip of that name. `wait` is the script waiting for a marker of it, if any.
///
/// A graph that took the event replaces whatever played, so the scripts waiting on the object end
/// with false; one that ignored it changed nothing, and the waiting script ends with false at once.
pub(crate) fn play_for_script(
    objects: &mut AnimatedObjects,
    scripts: &mut ScriptLink,
    reference: &str,
    name: &str,
    wait: Option<AwaitedEvent<'_>>,
) {
    let entity = refr_entity_id(reference);
    let outcome = match objects.send_event(entity, name) {
        GraphReply::NoGraph => return play_clip(objects, scripts, reference, name, wait),
        GraphReply::Accepted { time_left } => {
            tracing::info!(
                target: LOG_TARGET,
                "PlayAnimation({name:?}) on {reference}: its behavior graph took the event, {time_left:?} s of clip left"
            );
            match &wait {
                Some(awaited) => scripts.animation_replaced_by(reference, awaited.token),
                None => scripts.animation_replaced(reference),
            }
            match time_left {
                Some(seconds) if seconds > 0.0 => Ok(seconds),
                _ => Err(format!("the graph event {name:?} leaves no clip playing")),
            }
        }
        GraphReply::Ignored(reason) => {
            Err(format!("its behavior graph ignored {name:?}: {reason}"))
        }
        GraphReply::Failed(reason) => {
            tracing::error!(
                target: LOG_TARGET,
                "PlayAnimation({name:?}) on {reference}: its behavior graph failed: {reason}"
            );
            Err(format!("its behavior graph failed: {reason}"))
        }
    };
    if let Some(awaited) = wait {
        scripts.animation_wait_started(awaited.token, outcome);
    }
}

/// The clip path: plays the clip `name`; a waiting script waits for a marker of it.
fn play_clip(
    objects: &mut AnimatedObjects,
    scripts: &mut ScriptLink,
    reference: &str,
    name: &str,
    wait: Option<AwaitedEvent<'_>>,
) {
    let Some(played) = start_clip(objects, reference, name) else {
        if let Some(awaited) = wait {
            scripts
                .animation_wait_started(awaited.token, Err("the clip cannot be played".to_owned()));
        }
        return;
    };
    let Some(awaited) = wait else {
        scripts.animation_replaced(reference);
        return;
    };
    if played.has_marker(awaited.event) {
        scripts.animation_wait_started(awaited.token, Ok(played.length));
    } else {
        scripts.animation_replaced_by(reference, awaited.token);
        scripts.animation_wait_started(
            awaited.token,
            Err(format!(
                "the clip {:?} has no marker {:?}",
                played.name, awaited.event
            )),
        );
    }
}

pub(super) fn start_clip(
    objects: &mut AnimatedObjects,
    reference: &str,
    name: &str,
) -> Option<PlayedClip> {
    match objects.play_named(refr_entity_id(reference), name) {
        Ok(played) => {
            tracing::info!(
                target: LOG_TARGET,
                "PlayAnimation({name:?}) on {reference}: started {:?} ({:.3} s), its last pose holds",
                played.name,
                played.length
            );
            Some(played)
        }
        Err(error) => {
            tracing::warn!(
                target: LOG_TARGET,
                "PlayAnimation({name:?}) on {reference} plays nothing: {error}"
            );
            None
        }
    }
}
