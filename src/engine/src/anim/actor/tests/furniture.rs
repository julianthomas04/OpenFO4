//! The furniture slot of the animator: a furniture's graph plays its clip once in the swap slot
//! and reports its end, and the actor's own graphs come back when it leaves.

use super::{
    Actor, DT, FURNITURE, FURNITURE_ENTRY_SECONDS, FURNITURE_MIDPOINT, FURNITURE_POSE,
    FURNITURE_SECONDS, GUN, GUN_READY, PIPBOY, PIPBOY_UP, UNARMED, UNARMED_ENTRY_SECONDS,
    UNARMED_IDLE, WEAPON_ENTRY_SECONDS, WeaponDraws, actor_of, actor_with, assert_arm, count,
    equip, furniture_clip, furniture_graph, gun_graph, pipboy_graph, selector_of, standing,
    unarmed_graph,
};
use crate::anim::actor::{ActorCommand, ActorEvent, FurniturePhase, TRANSITION_TIMEOUT_SECONDS};
use crate::anim::behavior::AnnotationFilter;
use crate::anim::behavior::tests::{TestBehaviors, TestClips, instance};
use crate::anim::subgraphs::Role;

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
    actor.idle(FURNITURE_ENTRY_SECONDS + 0.2, &[]);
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

#[test]
fn a_furniture_graph_missing_its_start_event_fails_without_replacing_the_graph() {
    let mut furniture = furniture_graph("singlePlay");
    let event = furniture
        .events
        .iter_mut()
        .find(|event| *event == "activateStartFromStand")
        .unwrap();
    *event = "otherStart".to_owned();
    let behaviors = TestBehaviors::default()
        .with(UNARMED, unarmed_graph(None))
        .with(FURNITURE, furniture);
    let mut actor = actor_of(&[Role::Mt, Role::Furniture], behaviors).unwrap();
    actor.idle(DT, &[enter()]);
    assert_eq!(phase(&actor), FurniturePhase::Failed);
    assert_arm(&actor, UNARMED_IDLE);
}

#[test]
fn a_furniture_graph_without_a_single_play_clip_ends_after_the_transition_timeout() {
    let behaviors = TestBehaviors::default()
        .with(super::UNARMED, super::unarmed_graph(None))
        .with(FURNITURE, furniture_graph("looping"));
    let mut actor = actor_of(&[Role::Mt, Role::Furniture], behaviors).unwrap();
    actor.idle(0.5, &[]);

    actor.idle(TRANSITION_TIMEOUT_SECONDS - 1.0, &[enter()]);
    assert_eq!(phase(&actor), FurniturePhase::Starting);
    actor.idle(2.0, &[]);
    assert_eq!(phase(&actor), FurniturePhase::Ended);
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
fn a_blend_in_of_the_furniture_graph_shows_the_unarmed_pose_first() {
    let mut actor = furniture_actor();
    actor.idle(0.5, &[]);
    actor.idle(DT, &[enter()]);
    assert!(
        actor.arm_x() < FURNITURE_POSE,
        "the furniture blends in from the unarmed pose: arm at {}",
        actor.arm_x()
    );
}
