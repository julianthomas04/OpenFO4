//! A script's `PlayAnimation` and `PlayAnimationAndWait` meeting the animated objects: an object
//! that runs a behavior graph takes the name as a graph event, any other object plays the clip of
//! that name. Each way tells the waiting script how it went.

use super::furniture_annotations::{FORWARD_TARGET_PROJECTS, graph_events_for};
use super::{LOG_TARGET, ScriptLink, WaitStart};
use crate::papyrus::LatentToken;
use crate::rendering::animated_objects::{
    AnimatedObjectEvent, AnimatedObjects, GraphReply, PlayedClip,
};
use crate::rendering::auto_anim::AutoAnim;
use crate::rendering::hook_world::HookWorld;
use crate::sim::{FrameTimes, GraphEvent, SimWorld, refr_entity_id};

/// The wait a `PlayAnimationAndWait` registered: its token and the event it waits for.
pub(crate) struct AwaitedEvent<'a> {
    pub token: LatentToken,
    pub event: &'a str,
}

/// Plays `name` on `reference` for a script: as a graph event when the object runs a graph, else
/// as the clip of that name. `wait` is the script waiting for an event of it, if any.
///
/// A graph that took the event replaces whatever played, so the scripts waiting on the object end
/// with false; the waiting script then waits until its event comes, also when the graph raised it
/// while taking the event, and ends with false at once when the graph can never raise it. A graph
/// that ignored the event changed nothing; one that failed it is given up, and what it raised
/// then counts for no script. Either way the waiting script ends with false at once. What the
/// request raised reaches the scripts before the next request is made, so that it ends no wait
/// asked for later.
pub(crate) fn play_for_script(
    objects: &mut AnimatedObjects,
    scripts: &mut ScriptLink,
    reference: &str,
    name: &str,
    wait: Option<AwaitedEvent<'_>>,
) {
    request(objects, scripts, reference, name, wait);
    hand_over(objects, scripts);
}

/// Hands the scripts what the objects' animations can no longer raise and what they raised since
/// the last call; see [`ScriptLink::hear_object_animation`].
pub(crate) fn hand_over(objects: &mut AnimatedObjects, scripts: &mut ScriptLink) {
    scripts.hear_object_animation(objects.take_lost(), objects.take_markers());
}

/// One frame of the animated objects: the objects streamed in are registered, the graph events
/// the player's animation sent in the last simulation step are delivered to them, and only then
/// do the clips advance, which `tick_clips` does for the caller's clock, given the frame's times
/// with the world's time capped like the player's animation. An event sent in one frame
/// therefore reaches its graph in the next, before that graph's tick, and an object streamed in
/// this frame can take it. The dev hook of `auto_anim` counts the uncapped world time.
pub(in crate::rendering) fn advance_animated_objects(
    streamed: Vec<AnimatedObjectEvent>,
    sim: &mut SimWorld,
    objects: &mut AnimatedObjects,
    scripts: &mut ScriptLink,
    auto_anim: &mut AutoAnim,
    world_revealed: bool,
    times: FrameTimes,
    tick_clips: impl FnOnce(&mut AnimatedObjects, FrameTimes),
) {
    objects.apply_events(streamed);
    for command in objects.take_kinematic_releases() {
        sim.apply(command);
    }
    forward_graph_events(objects, scripts, sim.drain_graph_events());
    let annotations = graph_events_for(
        sim.drain_furniture_annotations(),
        objects,
        FORWARD_TARGET_PROJECTS,
    );
    forward_graph_events(objects, scripts, annotations);
    auto_anim.tick(
        times.world,
        || HookWorld {
            player_spawned: sim.player_eye().is_some(),
            revealed: world_revealed,
        },
        objects,
    );
    tick_clips(objects, times.world_capped());
    scripts.follow_steps(objects.steps());
    let kinematic = objects.kinematic_poses();
    if !kinematic.is_empty() {
        sim.set_kinematic_poses(kinematic);
    }
}

/// Delivers the graph events the player's animation sent, in order, each to the behavior graph
/// of its reference. A graph that took one replaces whatever played, as for a script's request.
/// The event is no script's `PlayAnimation`, so an object without a graph plays no clip for it.
/// What the graphs raise reaches the scripts with the frame's next [`hand_over`].
pub(crate) fn forward_graph_events(
    objects: &mut AnimatedObjects,
    scripts: &mut ScriptLink,
    events: Vec<GraphEvent>,
) {
    for GraphEvent { reference, name } in events {
        match objects.send_event(refr_entity_id(&reference), &name) {
            GraphReply::Accepted { time_left } => {
                tracing::info!(
                    target: LOG_TARGET,
                    "graph event {name:?} from the player on {reference}: its behavior graph took it, {time_left:?} s of clip left"
                );
                scripts.animation_replaced(&reference);
            }
            // The objects warn about it themselves, naming the graph and its state.
            GraphReply::Ignored(_) => {}
            GraphReply::Failed(reason) => {
                tracing::error!(target: LOG_TARGET, "graph event {name:?} from the player on {reference}: {reason}");
            }
            GraphReply::NoGraph => {
                tracing::warn!(
                    target: LOG_TARGET,
                    "graph event {name:?} from the player on {reference}: it runs no behavior graph"
                );
            }
        }
    }
}

fn request(
    objects: &mut AnimatedObjects,
    scripts: &mut ScriptLink,
    reference: &str,
    name: &str,
    wait: Option<AwaitedEvent<'_>>,
) {
    let entity = refr_entity_id(reference);
    let start = match objects.send_event(entity, name) {
        GraphReply::NoGraph => return play_clip(objects, scripts, reference, name, wait),
        GraphReply::Accepted { time_left } => {
            tracing::info!(
                target: LOG_TARGET,
                "PlayAnimation({name:?}) on {reference}: its behavior graph took the event, {time_left:?} s of clip left"
            );
            wait.as_ref()
                .and_then(|awaited| objects.cannot_raise(entity, awaited.event))
                .map_or(
                    WaitStart::Playing { clip_length: None },
                    WaitStart::GraphCannotRaise,
                )
        }
        GraphReply::Ignored(_) => WaitStart::IgnoredByGraph,
        GraphReply::Failed(reason) => {
            if wait.is_none() {
                tracing::error!(target: LOG_TARGET, "PlayAnimation({name:?}) on {reference}: {reason}");
            }
            WaitStart::GraphFailed(reason)
        }
    };
    match wait {
        Some(awaited) => scripts.animation_wait_started(awaited.token, start),
        None if start.replaces() => scripts.animation_replaced(reference),
        None => {}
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
            scripts.animation_wait_started(
                awaited.token,
                WaitStart::NotPlayed("the clip cannot be played".to_owned()),
            );
        }
        return;
    };
    let Some(awaited) = wait else {
        scripts.animation_replaced(reference);
        return;
    };
    let start = if played.has_marker(awaited.event) {
        WaitStart::Playing {
            clip_length: Some(played.length),
        }
    } else {
        WaitStart::PlayingWithoutEvent(format!(
            "the clip {:?} has no marker {:?}",
            played.name, awaited.event
        ))
    };
    scripts.animation_wait_started(awaited.token, start);
}

fn start_clip(objects: &mut AnimatedObjects, reference: &str, name: &str) -> Option<PlayedClip> {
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
