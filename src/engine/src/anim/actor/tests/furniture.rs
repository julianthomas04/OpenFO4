//! The furniture slot of the animator: a furniture's graph plays its clip once in the swap slot
//! and reports its end, and the actor's own graphs come back when it leaves.

use std::sync::Arc;

use glam::Vec3;

use super::furniture_entry::{
    INSTANT_EVENT, looping_graph_exiting_on, seatable_graph,
    seatable_graph_whose_clip_has_no_animation, seatable_graph_whose_clip_plays_at,
    single_play_graph_exiting_on, single_play_graph_with_an_exit,
};
use super::{
    Actor, ActorAnimator, AnimatorAssets, DT, FIRST_PERSON_BINDINGS, FURNITURE,
    FURNITURE_EXIT_POSE, FURNITURE_EXIT_REQUEST, FURNITURE_EXIT_SECONDS, FURNITURE_MIDPOINT,
    FURNITURE_POSE, FURNITURE_SEAT_POSE, FURNITURE_SECONDS, FURNITURE_START_AT_ONCE,
    FURNITURE_TABLE_UP, FURNITURE_TABLE_X, FURNITURE_TABLE_Z, GUN, GUN_READY, PIPBOY, PIPBOY_UP,
    UNARMED, UNARMED_ENTRY_SECONDS, UNARMED_IDLE, WEAPON_ENTRY_SECONDS, WeaponDraws, actor_of,
    actor_whose_furniture_clip_lasts, actor_with, actor_with_furniture_graph, arm_clip, assert_arm,
    compiled, count, equip, furniture_clip, furniture_graph, furniture_graph_entered_on, gun_graph,
    pipboy_graph, root_graph, seat_actor, selector_of, standing, unarmed_graph, unarmed_idle_clip,
};
use crate::anim::actor::furniture_entry::{ClipBindFault, EntryRefusal};
use crate::anim::actor::{
    ActorCommand, ActorEvent, EXIT_REQUEST_EVENT, FurniturePhase, TRANSITION_TIMEOUT_SECONDS,
};
use crate::anim::behavior::format::BehaviorFile;
use crate::anim::behavior::tests::{
    REST_X, TestBehaviors, TestClips, constant_clip, instance, skeleton,
};
use crate::anim::behavior::{AnnotationFilter, BehaviorResolver, BoundClip, ClipSource};
use crate::anim::binding::ClipBinding;
use crate::anim::skeleton::{Skeleton, Trs};
use crate::anim::subgraphs::{PathClipSource, Perspective, Role};
use crate::audio::test_support::SharedBuffer;

const START_ANNOTATION: &str = "CullBone.PipboyBone";
const ROLES: [Role; 4] = [Role::Mt, Role::Weapon, Role::Pipboy, Role::Furniture];

fn furniture_actor() -> Actor {
    actor_with(&ROLES, WeaponDraws::Gun).unwrap()
}

fn enter() -> ActorCommand {
    ActorCommand::EnterFurniture {
        keywords: vec!["0A56D7:Fallout4.esm".to_owned()],
    }
}
fn phase(actor: &Actor) -> FurniturePhase {
    actor.animator.furniture_phase()
}

fn clip_time(actor: &Actor) -> f32 {
    let clips = actor.animator.active_clip_states();
    assert_eq!(clips.len(), 1, "one clip plays: {clips:?}");
    clips[0].time
}

/// Ticks until `seconds` have passed with `commands` given on the first tick; returns the raw names
/// each tick raised, in order.
fn names_per_tick(actor: &mut Actor, seconds: f32, commands: &[ActorCommand]) -> Vec<Vec<String>> {
    let ticks = (seconds / DT).round() as usize;
    (0..ticks)
        .map(|tick| {
            let commands = if tick == 0 { commands } else { &[] };
            actor
                .animator
                .tick(DT, &standing(), commands, &mut actor.events)
                .unwrap();
            actor
                .animator
                .raised_names(AnnotationFilter::All)
                .map(str::to_owned)
                .collect()
        })
        .collect()
}

fn names(ticks: &[Vec<String>]) -> Vec<&str> {
    ticks.iter().flatten().map(String::as_str).collect()
}

/// What the table of the furniture clip asked of the body in one tick.
fn moved_by(actor: &mut Actor, commands: &[ActorCommand]) -> Vec3 {
    actor.idle(DT, commands);
    actor.animator.take_root_motion()
}

#[test]
fn the_furniture_clip_moves_the_actor_by_its_table_only_while_the_furniture_holds_the_slot() {
    let mut actor = furniture_actor();
    assert_eq!(
        moved_by(&mut actor, &[]),
        Vec3::ZERO,
        "before the furniture"
    );

    let mut total = moved_by(&mut actor, &[enter()]);
    while phase(&actor) != FurniturePhase::Ended {
        total += moved_by(&mut actor, &[]);
        assert!(
            total.length() < 10.0,
            "the table moved the body past its end: {total}"
        );
    }
    let table_end = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
    assert!(
        total.abs_diff_eq(table_end, 1e-4),
        "{total} against {table_end}"
    );
    assert_eq!(
        moved_by(&mut actor, &[]),
        Vec3::ZERO,
        "the clip holds its end"
    );

    moved_by(&mut actor, &[ActorCommand::LeaveFurniture]);
    actor.idle_until("the furniture graph to leave the slot", |actor| {
        phase(actor) == FurniturePhase::Inactive
    });
    assert_eq!(moved_by(&mut actor, &[]), Vec3::ZERO, "after the furniture");
}

#[test]
fn the_table_of_a_clip_another_graph_plays_while_the_furniture_waits_for_the_slot_moves_nothing() {
    let mut actor = furniture_actor();
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    let mut total = moved_by(&mut actor, &[ActorCommand::PipboyClose, enter()]);
    let mut waited_for_the_lowering = false;
    while phase(&actor) != FurniturePhase::Ended {
        let lowering = actor
            .animator
            .active_clip_states()
            .iter()
            .any(|clip| clip.name.as_deref() == Some("Down"));
        waited_for_the_lowering |= lowering && phase(&actor) == FurniturePhase::Starting;
        total += moved_by(&mut actor, &[]);
        assert!(
            total.length() < 10.0,
            "a table moved the body past the furniture's: {total}"
        );
    }

    assert!(
        waited_for_the_lowering,
        "the Pip-Boy's lowering clip played while the furniture waited"
    );
    let table_end = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
    assert!(
        total.abs_diff_eq(table_end, 1e-4),
        "{total} against {table_end}"
    );
}

#[test]
fn the_clip_the_furniture_entry_plays_is_named_while_the_furniture_holds_the_slot_and_not_after() {
    let mut actor = furniture_actor();
    actor.idle(DT, &[]);
    assert_eq!(actor.animator.furniture_enter_clip(), None, "before");

    actor.idle(DT, &[enter()]);
    assert_eq!(
        actor.animator.furniture_enter_clip(),
        Some("Furniture"),
        "the single-play clip of the entered state"
    );

    actor.idle_until("the furniture clip to end", |actor| {
        phase(actor) == FurniturePhase::Ended
    });
    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    actor.idle_until("the furniture graph to leave the slot", |actor| {
        phase(actor) == FurniturePhase::Inactive
    });
    assert_eq!(actor.animator.furniture_enter_clip(), None, "after");
}

#[test]
fn a_furniture_that_seats_in_a_loop_has_no_enter_clip() {
    let mut actor = seat_actor();
    actor.idle(DT, &[enter()]);
    actor.idle(0.5, &[]);

    assert_eq!(actor.animator.furniture_enter_clip(), None);
}

#[test]
fn the_tick_that_reaches_the_end_of_a_clip_between_two_ticks_still_moves_the_actor() {
    let mut actor = actor_whose_furniture_clip_lasts(FURNITURE_SECONDS + 0.5 * DT);

    let mut total = moved_by(&mut actor, &[enter()]);
    while phase(&actor) != FurniturePhase::Ended {
        total += moved_by(&mut actor, &[]);
        assert!(
            total.length() < 10.0,
            "the table moved the body past its end: {total}"
        );
    }

    let table_end = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
    assert!(
        total.abs_diff_eq(table_end, 1e-4),
        "{total} against {table_end}"
    );
}

#[test]
fn what_nobody_took_adds_up_over_the_ticks() {
    let mut actor = furniture_actor();

    actor.idle(DT, &[enter()]);
    actor.idle_until("the furniture clip to end", |actor| {
        phase(actor) == FurniturePhase::Ended
    });

    let table_end = Vec3::new(FURNITURE_TABLE_X, FURNITURE_TABLE_UP, FURNITURE_TABLE_Z);
    let total = actor.animator.take_root_motion();
    assert!(
        total.abs_diff_eq(table_end, 1e-4),
        "{total} against {table_end}"
    );
}

#[test]
fn the_clip_plays_once_and_the_end_is_reported_when_it_has_played_out_and_held() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);
    assert_eq!(phase(&actor), FurniturePhase::Inactive);

    let mut events = actor.idle(DT, &[enter()]);
    assert_eq!(phase(&actor), FurniturePhase::Playing);
    let mut playing_for = DT;
    while phase(&actor) == FurniturePhase::Playing {
        events.extend(actor.idle(DT, &[]));
        playing_for += DT;
        assert!(
            playing_for <= 2.0 * FURNITURE_SECONDS,
            "the end never came: clip at {}",
            clip_time(&actor)
        );
    }

    assert_eq!(phase(&actor), FurniturePhase::Ended);
    assert!(
        (playing_for - FURNITURE_SECONDS).abs() <= 2.0 * DT,
        "ended after {playing_for} s of a {FURNITURE_SECONDS} s clip"
    );
    assert!((clip_time(&actor) - FURNITURE_SECONDS).abs() < 1e-4);
    assert_arm(&actor, FURNITURE_POSE);
    assert!(
        events.is_empty(),
        "the furniture clip's annotations are no actor events: {events:?}"
    );

    events.extend(actor.idle(5.0, &[]));
    assert_eq!(phase(&actor), FurniturePhase::Ended);
    assert!(
        (clip_time(&actor) - FURNITURE_SECONDS).abs() < 1e-4,
        "the clip holds its end instead of wrapping: {}",
        clip_time(&actor)
    );
    assert_arm(&actor, FURNITURE_POSE);
    assert!(
        events.is_empty(),
        "nothing follows the end, in particular no lowered Pip-Boy: {events:?}"
    );
}

/// Seconds the furniture's single-play clip still plays; `None` while no such clip is active.
fn single_play_left(actor: &Actor) -> Option<f32> {
    actor
        .animator
        .active_clip_states()
        .iter()
        .find_map(|clip| clip.single_play_left)
}

#[test]
fn the_end_is_reported_on_the_very_tick_the_clip_has_played_out() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);
    actor.idle(DT, &[enter()]);

    let mut ticks = 1;
    while phase(&actor) == FurniturePhase::Playing {
        assert!(
            single_play_left(&actor).is_some_and(|left| left > 0.0),
            "the end was not reported on the tick the clip played out, tick {ticks}: {:?}",
            single_play_left(&actor)
        );
        actor.idle(DT, &[]);
        ticks += 1;
        assert!(
            ticks as f32 * DT <= 2.0 * FURNITURE_SECONDS,
            "the end never came"
        );
    }

    assert_eq!(phase(&actor), FurniturePhase::Ended);
    assert!(
        single_play_left(&actor).is_some_and(|left| left <= 0.0),
        "the end was reported before the clip played out, tick {ticks}: {:?}",
        single_play_left(&actor)
    );
}

#[test]
fn leaving_shows_the_unarmed_graphs_own_pose_at_once_and_clears_the_phase() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[enter()]);
    actor.idle_until("the end", |actor| phase(actor) == FurniturePhase::Ended);

    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    assert_eq!(phase(&actor), FurniturePhase::Inactive);
    assert_arm(&actor, UNARMED_IDLE);
    actor.idle(2.0, &[]);
    assert_arm(&actor, UNARMED_IDLE);
}

/// Leaving cuts to the unarmed graph although that graph has an entry transition: sending its
/// base-state event on the swap would fade the furniture pose out over that transition's blend, so
/// from the first tick the pose is the unarmed graph's with nothing of the furniture pose mixed in.
#[test]
fn leaving_cuts_to_the_unarmed_graph_even_when_it_has_an_entry_transition() {
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(Some(UNARMED_ENTRY_SECONDS)))
        .with(GUN, gun_graph(WeaponDraws::Gun, Some(WEAPON_ENTRY_SECONDS)))
        .with(PIPBOY, pipboy_graph())
        .with(FURNITURE, furniture_graph("singlePlay"));
    let mut actor = actor_of(&ROLES, behaviors).unwrap();
    actor.idle(0.5, &[enter()]);
    actor.idle_until("the end", |actor| phase(actor) == FurniturePhase::Ended);

    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    for _ in 0..((UNARMED_ENTRY_SECONDS / DT) as usize + 4) {
        assert_arm(&actor, UNARMED_IDLE);
        actor.idle(DT, &[]);
    }
}
#[test]
fn leaving_before_the_end_gives_the_slot_back_as_well() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[enter()]);
    assert_eq!(phase(&actor), FurniturePhase::Playing);

    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    actor.idle(2.0, &[]);
    assert_eq!(phase(&actor), FurniturePhase::Inactive);
    assert_arm(&actor, UNARMED_IDLE);
}

#[test]
fn the_pipboy_and_the_weapon_wait_for_the_actor_to_leave() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[enter()]);
    let ignored = actor.idle(
        0.3,
        &[ActorCommand::PipboyOpen, equip(), ActorCommand::PipboyClose],
    );
    assert_eq!(
        ignored,
        [
            ActorEvent::PipboyCommandIgnored,
            ActorEvent::PipboyCommandIgnored
        ]
    );
    assert_arm(&actor, FURNITURE_POSE);
    assert_eq!(phase(&actor), FurniturePhase::Playing);

    actor.idle_until("the end", |actor| phase(actor) == FurniturePhase::Ended);
    let events = actor.idle(3.0, &[ActorCommand::LeaveFurniture]);
    assert!(events.contains(&ActorEvent::DrawStarted), "{events:?}");
    assert_eq!(count(&events, &ActorEvent::PipboyRaised), 0);
    assert!(events.contains(&ActorEvent::EquipComplete), "{events:?}");
    assert_arm(&actor, GUN_READY);
}

#[test]
fn the_weapon_in_hand_is_hidden_for_the_furniture_and_drawn_again_after_it() {
    let mut actor = furniture_actor();
    let drawn = actor.idle(3.0, &[equip()]);
    assert!(drawn.contains(&ActorEvent::EquipComplete), "{drawn:?}");

    let entering = actor.idle(DT, &[enter()]);
    assert_eq!(entering, [ActorEvent::WeaponHidden]);
    actor.idle_until("the end", |actor| phase(actor) == FurniturePhase::Ended);

    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    let events = actor.idle(3.0, &[]);
    assert!(events.contains(&ActorEvent::DrawStarted), "{events:?}");
    assert!(events.contains(&ActorEvent::WeaponShown), "{events:?}");
    assert_arm(&actor, GUN_READY);
}

#[test]
fn a_furniture_asked_for_while_the_pipboy_is_up_starts_once_the_pipboy_is_down() {
    let mut actor = furniture_actor();
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    assert_arm(&actor, PIPBOY_UP);

    actor.idle(1.0, &[enter()]);
    assert_eq!(phase(&actor), FurniturePhase::Starting);
    assert_arm(&actor, PIPBOY_UP);

    actor.idle(DT, &[ActorCommand::PipboyClose]);
    actor.idle_until("the furniture to play", |actor| {
        phase(actor) == FurniturePhase::Playing
    });
    assert_arm(&actor, FURNITURE_POSE);
}

#[test]
fn furniture_waits_for_the_pipboy_lowering_clip_after_the_slot_is_replaced() {
    let mut actor = furniture_actor();
    actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    actor.idle(DT, &[ActorCommand::PipboyClose, enter()]);
    let mut saw_replaced_slot = false;
    let mut lowered = false;
    for _ in 0..300 {
        let events = actor.idle(DT, &[]);
        if !actor.animator.pipboy_holds_slot() && !lowered {
            saw_replaced_slot = true;
            assert_eq!(phase(&actor), FurniturePhase::Starting);
        }
        if events.contains(&ActorEvent::PipboyLowered) {
            lowered = true;
        }
        if phase(&actor) == FurniturePhase::Playing {
            assert!(lowered);
            break;
        }
    }
    assert!(saw_replaced_slot && lowered);
    assert_eq!(phase(&actor), FurniturePhase::Playing);
}

#[test]
fn a_furniture_without_a_subgraph_fails_and_the_actor_keeps_its_graphs() {
    let mut actor = actor_with(&[Role::Mt, Role::Weapon], WeaponDraws::Gun).unwrap();
    actor.idle(3.0, &[equip()]);
    assert_arm(&actor, GUN_READY);

    let events = actor.idle(DT, &[enter()]);
    assert_eq!(phase(&actor), FurniturePhase::Failed);
    assert_eq!(events, [ActorEvent::WeaponHidden, ActorEvent::WeaponShown]);

    let later = actor.idle(3.0, &[]);
    assert!(later.is_empty(), "no retry loop: {later:?}");
    assert_eq!(phase(&actor), FurniturePhase::Failed);
    assert_arm(&actor, GUN_READY);

    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    assert_eq!(phase(&actor), FurniturePhase::Inactive);
    assert_arm(&actor, GUN_READY);
}

#[test]
fn a_furniture_graph_that_cannot_be_loaded_fails_the_same_way() {
    let behaviors = TestBehaviors::default()
        .with(super::UNARMED, super::unarmed_graph(None))
        .with(super::GUN, super::gun_graph(WeaponDraws::Gun, None))
        .with(super::PIPBOY, super::pipboy_graph());
    let mut actor = actor_of(&ROLES, behaviors).unwrap();
    actor.idle(0.5, &[]);

    actor.idle(DT, &[enter()]);
    assert_eq!(phase(&actor), FurniturePhase::Failed);
    actor.idle(1.0, &[]);
    assert_eq!(phase(&actor), FurniturePhase::Failed);
    assert_arm(&actor, UNARMED_IDLE);
}

/// A failed swap back to the unarmed graph keeps the furniture; asking again once the graph is
/// available succeeds and the Pip-Boy works again. The unarmed graph is unavailable while the
/// selector knows no unarmed subgraph.
#[test]
fn a_failed_exit_keeps_the_furniture_and_a_later_leave_retries_it() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[enter()]);
    actor.idle_until("the end", |actor| phase(actor) == FurniturePhase::Ended);

    actor
        .animator
        .replace_selector(selector_of(&[Role::Furniture]));
    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    assert_eq!(phase(&actor), FurniturePhase::Failed);
    assert_arm(&actor, FURNITURE_POSE);
    let ignored = actor.idle(DT, &[ActorCommand::PipboyOpen]);
    assert_eq!(ignored, [ActorEvent::PipboyCommandIgnored]);
    assert_eq!(phase(&actor), FurniturePhase::Failed);

    actor.animator.replace_selector(selector_of(&ROLES));
    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    assert_eq!(phase(&actor), FurniturePhase::Inactive);
    assert_arm(&actor, UNARMED_IDLE);

    let events = actor.idle(1.5, &[ActorCommand::PipboyOpen]);
    assert!(events.contains(&ActorEvent::PipboyRaised), "{events:?}");
    assert_eq!(count(&events, &ActorEvent::PipboyCommandIgnored), 0);
    assert_arm(&actor, PIPBOY_UP);
}

const BLENDING_ENTRY: &str = "blendIntoTheFixture";
const AT_ONCE_ENTRY: &str = "snapIntoTheFixture";

fn actor_with_furniture_entered_on(blending: &str, at_once: &str) -> Actor {
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(
            FURNITURE,
            furniture_graph_entered_on("singlePlay", blending, at_once),
        );
    actor_of(&[Role::Mt, Role::Furniture], behaviors).unwrap()
}

#[test]
fn a_furniture_graph_is_entered_by_the_zero_duration_event_it_declares_whatever_that_is_called() {
    let mut actor = actor_with_furniture_entered_on(BLENDING_ENTRY, AT_ONCE_ENTRY);

    actor.idle(DT, &[enter()]);

    assert_eq!(phase(&actor), FurniturePhase::Playing);
    assert_arm(&actor, FURNITURE_POSE);
}

#[test]
fn a_furniture_graph_the_rule_refuses_fails_without_replacing_the_graph() {
    let mut actor = actor_with_furniture_graph(furniture_graph("looping"));

    actor.idle(DT, &[enter()]);

    assert_eq!(phase(&actor), FurniturePhase::Failed);
    assert_arm(&actor, UNARMED_IDLE);
}

#[test]
fn a_looping_furniture_graph_stays_starting_past_the_transition_timeout_and_warns_once() {
    let mut actor = seat_actor();
    actor.idle(0.5, &[]);
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    actor.idle(TRANSITION_TIMEOUT_SECONDS - 1.0, &[enter()]);
    let before_the_timeout = phase(&actor);
    actor.idle(3.0 * TRANSITION_TIMEOUT_SECONDS, &[]);
    drop(guard);

    assert_eq!(before_the_timeout, FurniturePhase::Starting);
    assert_eq!(phase(&actor), FurniturePhase::Starting);
    assert_arm(&actor, FURNITURE_SEAT_POSE);
    let warnings = log.drain();
    assert_eq!(
        warnings
            .matches("played no single-play clip within")
            .count(),
        1,
        "{warnings}"
    );
}

#[test]
fn a_second_entry_into_the_same_furniture_graph_resolves_the_derived_event_as_the_first_did() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[enter()]);
    actor.idle(DT, &[ActorCommand::LeaveFurniture]);
    actor.idle(0.5, &[]);
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    let entry_tick = names_per_tick(&mut actor, DT, &[enter()]);
    drop(guard);

    assert_eq!(phase(&actor), FurniturePhase::Playing);
    let starts = names(&entry_tick)
        .into_iter()
        .filter(|name| *name == START_ANNOTATION)
        .count();
    assert_eq!(starts, 1);
    let warnings = log.drain();
    assert!(!warnings.contains("no loaded graph knows"), "{warnings}");
}

fn exit_request() -> ActorCommand {
    ActorCommand::FurnitureEvent(FURNITURE_EXIT_REQUEST)
}

#[test]
fn an_exit_request_in_the_seat_plays_the_exit_clip_once_and_reports_its_end() {
    let mut actor = seat_actor();
    actor.idle(0.5, &[]);
    actor.idle(TRANSITION_TIMEOUT_SECONDS + 1.0, &[enter()]);
    let seated = phase(&actor);
    let seat_pose = actor.arm_x();

    actor.idle(DT, &[exit_request()]);
    let exiting = phase(&actor);
    let mut exited_after = DT;
    while phase(&actor) == FurniturePhase::Playing {
        actor.idle(DT, &[]);
        exited_after += DT;
        assert!(
            exited_after <= 2.0 * FURNITURE_EXIT_SECONDS,
            "the end never came"
        );
    }

    assert_eq!(seated, FurniturePhase::Starting);
    assert!(
        (seat_pose - FURNITURE_SEAT_POSE).abs() < 1e-4,
        "{seat_pose}"
    );
    assert_eq!(exiting, FurniturePhase::Playing);
    assert_eq!(phase(&actor), FurniturePhase::Ended);
    assert!(
        (exited_after - FURNITURE_EXIT_SECONDS).abs() <= 2.0 * DT,
        "ended {exited_after} s after the request"
    );
    assert_arm(&actor, FURNITURE_EXIT_POSE);
}

#[test]
fn a_furniture_event_outside_the_furniture_slot_is_warned_about_and_never_sent() {
    let mut actor = seat_actor();
    actor.idle(0.5, &[]);
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    actor.idle(DT, &[exit_request()]);
    drop(guard);
    actor.idle(1.0, &[enter()]);

    let warnings = log.drain();
    assert_eq!(
        warnings.matches("outside the furniture slot").count(),
        1,
        "{warnings}"
    );
    assert_eq!(phase(&actor), FurniturePhase::Starting, "still seated");
    assert_arm(&actor, FURNITURE_SEAT_POSE);
}

#[test]
fn a_second_entry_while_in_furniture_changes_nothing() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[enter()]);
    let time = clip_time(&actor);

    actor.idle(DT, &[enter()]);
    assert_eq!(phase(&actor), FurniturePhase::Playing);
    assert!(clip_time(&actor) > time, "the clip plays on, not restarted");
}

/// The start event reaches the furniture graph before its first advance, so the clip it restarts
/// has not yet played: an annotation at the very start of the clip fires once, in the swap-in step.
#[test]
fn an_annotation_at_the_start_of_the_furniture_clip_fires_once() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);

    let ticks = names_per_tick(&mut actor, 4.0 * FURNITURE_SECONDS, &[enter()]);

    let starts: Vec<usize> = ticks
        .iter()
        .enumerate()
        .filter(|(_, raised)| raised.iter().any(|name| name == START_ANNOTATION))
        .map(|(tick, _)| tick)
        .collect();
    assert_eq!(starts, [0]);
}

/// The transition's flags (`allowSelfTransitionByTransitionFromAnyState` and `isGlobalWildcard`)
/// let the start event enter the state the graph is in, which restarts the clip.
#[test]
fn a_start_event_sent_to_the_running_graph_restarts_the_clip() {
    let mut clips = TestClips::default().with("Furniture.hkt", furniture_clip());
    let mut instance = instance(&furniture_graph("singlePlay"), &mut clips);
    let start = instance.names().event_id("activateStartFromStand").unwrap();
    let mut played = 0.0;
    while played < FURNITURE_MIDPOINT {
        instance.tick(DT, &[], &[]).unwrap();
        played += DT;
    }
    let before = instance.active_clip_states()[0].time;

    let output = instance.tick(DT, &[], &[start]).unwrap();

    assert!(instance.active_clip_states()[0].time < before);
    assert!(
        output
            .raised_names(instance.names(), AnnotationFilter::All)
            .any(|name| name == START_ANNOTATION)
    );
}

/// A weapon's draw sends its start event after the new graph's first advance, as before: the gun
/// graph's equip clip, restarted by `weapEquip`, fires an annotation at its start twice
/// (`loadout.rs` `start_draw`). The Pip-Boy's open (`raise_pipboy`) and the unarmed graph's
/// `g_archetypeBaseStateStart` (`plan`) use the same `AfterFirstAdvance` order; the
/// `the_pipboy_graph_never_shows_its_raised_idle_before_the_raise` test covers the first.
#[test]
fn a_weapon_swap_still_sends_its_event_after_the_first_advance() {
    let mut actor = super::actor_entered_by_transitions();
    actor.idle(0.5, &[]);

    let ticks = names_per_tick(&mut actor, 1.0, &[equip()]);

    let starts: Vec<usize> = ticks
        .iter()
        .enumerate()
        .filter(|(_, raised)| raised.iter().any(|name| name == "EquipStart"))
        .map(|(tick, _)| tick)
        .collect();
    assert_eq!(starts, [0, 1]);
}

#[test]
fn the_names_come_graph_events_first_then_annotations_in_clip_time_order() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);

    let ticks = names_per_tick(&mut actor, 4.0 * FURNITURE_SECONDS, &[enter()]);

    let after_the_start: Vec<&str> = names(&ticks)
        .into_iter()
        .filter(|name| *name != START_ANNOTATION)
        .collect();
    assert_eq!(
        after_the_start,
        [
            "idleChairSittingNoPerspectiveSwitch",
            "pipboyIdleRoot",
            "ReevaluateGraphState",
            "idleChairGetUp",
        ]
    );
    let midpoint = ticks
        .iter()
        .find(|raised| raised.iter().any(|name| name == "pipboyIdleRoot"))
        .unwrap();
    assert_eq!(
        midpoint,
        &["idleChairSittingNoPerspectiveSwitch", "pipboyIdleRoot"],
        "the graph event of the frame that crosses {FURNITURE_MIDPOINT} s comes before its annotation"
    );
}

#[test]
fn a_furniture_entered_by_the_zero_duration_event_shows_its_own_pose_in_the_entry_tick() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);

    actor.idle(DT, &[enter()]);

    assert_arm(&actor, FURNITURE_POSE);
}

const SECONDS_TO_SETTLE: f32 = 30.0;
const OUTSIDE_THE_SLOT: &str = "outside the furniture slot";

#[test]
fn an_exit_request_made_while_the_entry_waits_is_kept_and_delivered_once_after_it() {
    let mut actor = seat_actor();
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    actor.idle(DT, &[enter(), exit_request()]);
    actor.idle(SECONDS_TO_SETTLE, &[]);
    drop(guard);

    assert_eq!(phase(&actor), FurniturePhase::Ended);
    let warnings = log.drain();
    assert!(!warnings.contains(OUTSIDE_THE_SLOT), "{warnings}");
}

#[test]
fn without_an_exit_request_the_entered_looping_seat_takes_no_exit() {
    let mut actor = seat_actor();

    actor.idle(DT, &[enter()]);
    actor.idle(SECONDS_TO_SETTLE, &[]);

    assert_ne!(phase(&actor), FurniturePhase::Ended);
}

#[test]
fn a_second_exit_request_while_the_entry_waits_replaces_the_first_with_one_warning() {
    let mut actor = seat_actor();
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    actor.idle(DT, &[enter(), exit_request(), exit_request()]);
    drop(guard);

    let warnings = log.drain();
    assert_eq!(warnings.matches("replaces").count(), 1, "{warnings}");
}

const MADE_UP_KEYWORD: &str = "0A5301:Test.esm";
const FIXTURE_ANIMATION: &str = "Fixture.hkt";

fn made_up_keywords() -> Vec<String> {
    vec![MADE_UP_KEYWORD.to_owned()]
}

#[test]
fn the_pre_move_check_and_the_swap_both_derive_the_zero_duration_event() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);

    let checked = actor.animator.furniture_entry(&made_up_keywords()).unwrap();
    actor.idle(DT, &[enter()]);

    assert_eq!(&*checked.event, FURNITURE_START_AT_ONCE);
    assert_arm(&actor, FURNITURE_POSE);
}

/// The debug lines that say a furniture graph was entered, which `run` wrote.
fn entry_lines_of(run: impl FnOnce()) -> Vec<String> {
    let log = SharedBuffer::default();
    let guard = log.capture("debug");
    run();
    drop(guard);
    log.drain()
        .lines()
        .filter(|line| line.contains("entered by"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn an_entry_writes_one_debug_line_naming_the_graph_and_the_event_that_entered_it() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);

    let lines = entry_lines_of(|| {
        actor.idle(DT, &[enter()]);
    });

    assert_eq!(phase(&actor), FurniturePhase::Playing);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("DEBUG"), "{}", lines[0]);
    assert!(
        lines[0].ends_with(&format!(
            "sim: furniture graph {FURNITURE}: entered by '{FURNITURE_START_AT_ONCE}'"
        )),
        "{}",
        lines[0]
    );
}

#[test]
fn a_swap_that_is_no_furniture_entry_writes_no_furniture_graph_line() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);
    let log = SharedBuffer::default();
    let guard = log.capture("debug");

    let drawn = actor.idle(3.0, &[equip()]);
    drop(guard);

    assert!(drawn.contains(&ActorEvent::EquipComplete), "{drawn:?}");
    let lines = log.drain();
    assert!(!lines.contains("furniture graph"), "{lines}");
}

/// Serves the furniture graph to its first asker only, so that the entry rule reads it and the
/// swap that follows cannot.
struct ServesTheFurnitureGraphOnce {
    behaviors: TestBehaviors,
    served: bool,
}

impl BehaviorResolver for ServesTheFurnitureGraphOnce {
    fn behavior(
        &mut self,
        referrer: Option<&str>,
        raw_behavior_name: &str,
    ) -> Option<Arc<BehaviorFile>> {
        let is_the_furniture_graph = self.behaviors.identity(referrer, raw_behavior_name)
            == self.behaviors.identity(None, FURNITURE);
        if is_the_furniture_graph && std::mem::replace(&mut self.served, true) {
            return None;
        }
        self.behaviors.behavior(referrer, raw_behavior_name)
    }

    fn identity(&self, referrer: Option<&str>, raw_behavior_name: &str) -> String {
        self.behaviors.identity(referrer, raw_behavior_name)
    }
}

#[test]
fn an_entry_whose_swap_fails_after_the_entry_rule_passed_writes_no_entry_line() {
    let mut animator = animator_resolving(
        ServesTheFurnitureGraphOnce {
            behaviors: furniture_behaviors(seatable_graph()),
            served: false,
        },
        Some(fixture_clip_bound_to(&skeleton())),
    );
    let mut events = Vec::new();
    for _ in 0..30 {
        animator.tick(DT, &standing(), &[], &mut events).unwrap();
    }

    let lines = entry_lines_of(|| {
        animator
            .tick(DT, &standing(), &[enter()], &mut events)
            .unwrap();
    });

    assert_eq!(animator.furniture_phase(), FurniturePhase::Failed);
    assert_eq!(lines, Vec::<String>::new());
}

#[test]
fn the_pre_move_check_writes_no_entry_line_whether_it_admits_the_furniture_or_refuses_it() {
    let mut admitting = animator_whose_fixture_clip_is(Some(fixture_clip_bound_to(&skeleton())));
    let mut refusing = animator_whose_fixture_clip_is(None);

    let lines = entry_lines_of(|| {
        admitting.furniture_entry(&made_up_keywords()).unwrap();
        refusing
            .furniture_entry(&made_up_keywords())
            .expect_err("the furniture was admitted");
    });

    assert_eq!(lines, Vec::<String>::new());
}

struct FixtureClips {
    others: TestClips,
    fixture: Option<BoundClip>,
}

impl PathClipSource for FixtureClips {
    fn clip(&mut self, raw_animation_name: &str, _anim_paths: &[String]) -> Option<BoundClip> {
        if raw_animation_name == FIXTURE_ANIMATION {
            return self.fixture.clone();
        }
        ClipSource::clip(&mut self.others, raw_animation_name)
    }
}

fn three_joint_skeleton() -> Skeleton {
    let rest = Trs {
        translation: Vec3::new(REST_X, 0.0, 0.0),
        ..Trs::IDENTITY
    };
    Skeleton::new(
        vec!["Root".to_owned(), "Arm".to_owned(), "Hand".to_owned()],
        vec![None, Some(0), Some(1)],
        vec![rest; 3],
    )
    .unwrap()
}

fn fixture_clip_bound_to(skeleton: &Skeleton) -> BoundClip {
    let clip = constant_clip("Fixture", 1.0, FURNITURE_POSE);
    let binding = ClipBinding::resolve(&clip, skeleton).unwrap();
    BoundClip {
        clip: Arc::new(clip),
        binding: Arc::new(binding),
        additive: None,
    }
}

fn animator_whose_fixture_clip_is(fixture: Option<BoundClip>) -> ActorAnimator {
    animator_with(fixture, seatable_graph())
}

fn furniture_behaviors(furniture_graph: BehaviorFile) -> TestBehaviors {
    TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(FURNITURE, furniture_graph)
}

fn animator_with(fixture: Option<BoundClip>, furniture_graph: BehaviorFile) -> ActorAnimator {
    animator_resolving(furniture_behaviors(furniture_graph), fixture)
}

fn animator_resolving(
    behaviors: impl BehaviorResolver + Send + 'static,
    fixture: Option<BoundClip>,
) -> ActorAnimator {
    let others = TestClips::default()
        .with("UnarmedIdle.hkt", unarmed_idle_clip())
        .with("UnarmedRun.hkt", arm_clip("UnarmedRun", 1.0, 2.0, &[]))
        .with("Left.hkt", arm_clip("Left", 1.0, 3.0, &[]));
    ActorAnimator::new(
        compiled(&root_graph(), &mut TestBehaviors::default()),
        AnimatorAssets {
            seed: 1,
            selector: selector_of(&[Role::Mt, Role::Furniture]),
            perspective: Perspective::First,
            actor_keywords: Vec::new(),
            behaviors: Box::new(behaviors),
            clips: Box::new(FixtureClips { others, fixture }),
        },
        FIRST_PERSON_BINDINGS,
    )
    .unwrap()
}

fn refusal_of_the_fixture_clip(fixture: Option<BoundClip>) -> EntryRefusal {
    animator_whose_fixture_clip_is(fixture)
        .furniture_entry(&made_up_keywords())
        .expect_err("the furniture was admitted")
}

#[test]
fn a_single_play_furniture_whose_clip_the_source_cannot_find_is_refused_as_not_bound() {
    let refusal = refusal_of_the_fixture_clip(None);

    assert!(
        matches!(
            refusal,
            EntryRefusal::EntryClipNotBound {
                cause: ClipBindFault::NotFound,
                ..
            }
        ),
        "{refusal:?}"
    );
}

#[test]
fn a_single_play_furniture_whose_clip_has_another_joint_count_is_refused_as_not_bound() {
    let refusal = refusal_of_the_fixture_clip(Some(fixture_clip_bound_to(&three_joint_skeleton())));

    let EntryRefusal::EntryClipNotBound {
        cause: ClipBindFault::JointCountMismatch { found, expected },
        ..
    } = refusal
    else {
        panic!("not refused as a clip with another joint count: {refusal:?}");
    };
    assert_eq!((found, expected), (3, 2));
}

#[test]
fn a_single_play_furniture_whose_clip_binds_is_admitted_and_names_the_clip() {
    let mut animator = animator_whose_fixture_clip_is(Some(fixture_clip_bound_to(&skeleton())));

    let entry = animator.furniture_entry(&made_up_keywords()).unwrap();

    assert_eq!(&*entry.event, INSTANT_EVENT);
    assert_eq!(entry.entered_clip.as_deref(), Some(FIXTURE_ANIMATION));
}

fn animator_with_the_clip_speed(speed: f32) -> ActorAnimator {
    animator_with(
        Some(fixture_clip_bound_to(&skeleton())),
        seatable_graph_whose_clip_plays_at(speed),
    )
}

#[test]
fn a_single_play_clip_whose_playback_speed_is_not_above_zero_is_refused_naming_the_speed() {
    for speed in [0.0, -1.0] {
        let refusal = animator_with_the_clip_speed(speed)
            .furniture_entry(&made_up_keywords())
            .expect_err("the furniture was admitted");

        assert!(
            matches!(refusal, EntryRefusal::EntryClipSpeedNotPositive { .. }),
            "{speed}: {refusal:?}"
        );
    }
}

#[test]
fn a_single_play_clip_with_a_positive_playback_speed_is_admitted() {
    let entry = animator_with_the_clip_speed(1.0)
        .furniture_entry(&made_up_keywords())
        .unwrap();

    assert_eq!(&*entry.event, INSTANT_EVENT);
}

#[test]
fn a_single_play_entry_that_also_has_an_exit_is_refused_when_its_entered_clip_is_unbound() {
    let refusal = animator_with(None, single_play_graph_with_an_exit())
        .furniture_entry(&made_up_keywords())
        .expect_err("the furniture was admitted");

    assert!(
        matches!(refusal, EntryRefusal::EntryClipNotBound { .. }),
        "{refusal:?}"
    );
}

#[test]
fn a_single_play_entry_that_takes_the_leave_event_is_refused_when_its_entered_clip_is_unbound() {
    let refusal = animator_with(None, single_play_graph_exiting_on(EXIT_REQUEST_EVENT))
        .furniture_entry(&made_up_keywords())
        .expect_err("the furniture was admitted");

    assert!(
        matches!(refusal, EntryRefusal::EntryClipNotBound { .. }),
        "{refusal:?}"
    );
}
#[test]
fn the_unbound_clip_refusal_names_the_animation() {
    let refusal = refusal_of_the_fixture_clip(None);

    assert!(refusal.to_string().contains(FIXTURE_ANIMATION), "{refusal}");
}

#[test]
fn the_two_causes_of_an_unbound_clip_read_differently() {
    let not_found = refusal_of_the_fixture_clip(None).to_string();
    let mismatch =
        refusal_of_the_fixture_clip(Some(fixture_clip_bound_to(&three_joint_skeleton())))
            .to_string();

    assert_ne!(not_found, mismatch);
}

#[test]
fn a_single_play_clip_without_an_animation_name_is_refused_as_not_bound() {
    let refusal = animator_with(
        Some(fixture_clip_bound_to(&skeleton())),
        seatable_graph_whose_clip_has_no_animation(),
    )
    .furniture_entry(&made_up_keywords())
    .expect_err("the furniture was admitted");

    let EntryRefusal::EntryClipNotBound { animation, cause } = refusal else {
        panic!("not refused as a clip that cannot be bound: {refusal:?}");
    };
    assert_eq!(animation, "");
    assert!(matches!(cause, ClipBindFault::NotFound), "{cause:?}");
}

#[test]
fn a_looping_furniture_whose_clip_the_source_cannot_find_is_still_admitted() {
    let entry = animator_with(None, looping_graph_exiting_on(EXIT_REQUEST_EVENT))
        .furniture_entry(&made_up_keywords())
        .unwrap();

    assert_eq!(&*entry.event, INSTANT_EVENT);
}

#[test]
fn a_furniture_the_selector_gives_no_subgraph_is_refused_by_name() {
    let mut actor = actor_with(&[Role::Mt], WeaponDraws::Gun).unwrap();

    let refusal = actor
        .animator
        .furniture_entry(&made_up_keywords())
        .expect_err("the furniture was admitted");

    let EntryRefusal::NoFurnitureSubgraph { cause } = &refusal else {
        panic!("not refused for want of a furniture subgraph: {refusal:?}");
    };
    assert_eq!(cause, "no furniture subgraph applies to the actor");
}

struct SharedFurnitureFiles {
    root: Arc<BehaviorFile>,
    child: Arc<BehaviorFile>,
    others: TestBehaviors,
}

impl BehaviorResolver for SharedFurnitureFiles {
    fn behavior(&mut self, referrer: Option<&str>, name: &str) -> Option<Arc<BehaviorFile>> {
        match self.identity(referrer, name).as_str() {
            "shared/behaviors/furniture.hkx" => Some(Arc::clone(&self.root)),
            "shared/behaviors/inner.hkx" => Some(Arc::clone(&self.child)),
            _ => self.others.behavior(referrer, name),
        }
    }

    fn identity(&self, referrer: Option<&str>, name: &str) -> String {
        let name = name.replace('\\', "/").to_lowercase();
        if name.starts_with("behaviors/") {
            let unit = if referrer.is_some_and(|file| file.starts_with("shared/")) {
                "shared"
            } else {
                "running"
            };
            format!("{unit}/{name}")
        } else {
            name
        }
    }
}

#[test]
fn furniture_entry_resolves_a_shared_roots_reference_in_the_shared_unit() {
    let mut outer = crate::anim::behavior::tests::Graph::new("Behaviors/Furniture.hkx");
    let reference = outer.node(
        "hkbBehaviorReferenceGenerator",
        Some("Inner"),
        serde_json::json!({ "behaviorName": "Behaviors/Inner.hkx" }),
    );
    let behaviors = SharedFurnitureFiles {
        root: Arc::new(outer.file(reference)),
        child: Arc::new(seatable_graph()),
        others: TestBehaviors::default().with(UNARMED, unarmed_graph(None)),
    };
    let selector = crate::anim::subgraphs::SubgraphSelector::new(vec![
        super::subgraph(0, Role::Mt, UNARMED),
        super::subgraph(1, Role::Furniture, "Shared/Behaviors/Furniture.hkx"),
    ]);
    let clips = FixtureClips {
        others: TestClips::default().with("UnarmedIdle.hkt", unarmed_idle_clip()),
        fixture: Some(fixture_clip_bound_to(&skeleton())),
    };
    let mut animator = ActorAnimator::new(
        compiled(&root_graph(), &mut TestBehaviors::default()),
        AnimatorAssets {
            seed: 1,
            selector,
            perspective: Perspective::First,
            actor_keywords: Vec::new(),
            behaviors: Box::new(behaviors),
            clips: Box::new(clips),
        },
        FIRST_PERSON_BINDINGS,
    )
    .unwrap();

    assert_eq!(
        animator
            .furniture_entry(&made_up_keywords())
            .ok()
            .map(|entry| entry.event.to_string()),
        Some(INSTANT_EVENT.to_owned())
    );
}
