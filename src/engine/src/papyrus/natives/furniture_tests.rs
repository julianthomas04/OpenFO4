//! `Actor.GetSitState` and `ObjectReference.IsFurnitureInUse` against the fake host.

use crate::papyrus::effects::SitState;
use crate::papyrus::test_pex::{FunctionBuilder, ObjectBuilder, boolean, func, id, none, script};
use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts, host_form};
use crate::papyrus::value::Value;

const PLAYER: &str = "player";

fn result_of(body: FunctionBuilder, parent: &str) -> ObjectBuilder {
    script("T")
        .parent(parent)
        .variable("result", "Var", none())
        .function(body)
}

fn answer(harness: &mut Harness) -> Value {
    harness.run();
    assert_eq!(harness.vm.stats().errors, 0);
    harness.variable(REF, "T", "result")
}

/// The player's `GetSitState`, asked from a script on a reference.
fn player_sit_state(host_state: Option<SitState>) -> Value {
    let body = func("OnInit")
        .local("player", "Actor")
        .local("state", "Int")
        .global_call("Game", "GetPlayer", "player", vec![])
        .method("GetSitState", id("player"), "state", vec![])
        .op(
            crate::papyrus::opcode::Opcode::Assign,
            [id("result"), id("state")],
        );
    let mut harness =
        Harness::new(Scripts::with_base_types().add(result_of(body, "ObjectReference")));
    harness.attach(REF, "T");
    harness.host.player = Some(host_form(PLAYER, "Actor"));
    if let Some(state) = host_state {
        harness.host.sit_states.insert(PLAYER.to_owned(), state);
    }
    answer(&mut harness)
}

#[test]
fn get_sit_state_is_zero_while_the_host_knows_no_furniture() {
    assert_eq!(player_sit_state(None), Value::Int(0));
}

#[test]
fn get_sit_state_answers_the_number_of_the_hosts_state() {
    for (state, expected) in [
        (SitState::NotSitting, 0),
        (SitState::SittingDown, 2),
        (SitState::WantsToStand, 4),
    ] {
        assert_eq!(
            player_sit_state(Some(state)),
            Value::Int(expected),
            "{state:?}"
        );
    }
}

#[test]
fn get_sit_state_asks_about_the_actor_it_is_called_on() {
    let body = func("OnInit")
        .local("state", "Int")
        .method("GetSitState", id("self"), "state", vec![])
        .op(
            crate::papyrus::opcode::Opcode::Assign,
            [id("result"), id("state")],
        );
    let mut harness = Harness::new(Scripts::with_base_types().add(result_of(body, "Actor")));
    harness.attach(REF, "T");
    harness
        .host
        .sit_states
        .insert(PLAYER.to_owned(), SitState::SittingDown);

    assert_eq!(answer(&mut harness), Value::Int(0));
}

fn furniture_in_use(in_use: bool, ignore_reserved: bool) -> Value {
    let body = func("OnInit")
        .local("used", "Bool")
        .method(
            "IsFurnitureInUse",
            id("self"),
            "used",
            vec![boolean(ignore_reserved)],
        )
        .op(
            crate::papyrus::opcode::Opcode::Assign,
            [id("result"), id("used")],
        );
    let mut harness =
        Harness::new(Scripts::with_base_types().add(result_of(body, "ObjectReference")));
    harness.attach(REF, "T");
    if in_use {
        harness.host.furniture_in_use.insert(REF.to_owned());
    }
    answer(&mut harness)
}

#[test]
fn is_furniture_in_use_answers_the_host_whether_or_not_reservations_are_ignored() {
    for ignore_reserved in [false, true] {
        assert_eq!(furniture_in_use(true, ignore_reserved), Value::Bool(true));
        assert_eq!(furniture_in_use(false, ignore_reserved), Value::Bool(false));
    }
}

#[test]
fn both_natives_refuse_a_call_without_a_self_object() {
    use crate::papyrus::effects::{NoQuests, NoSounds};
    use crate::papyrus::name::Name;
    use crate::papyrus::natives::{NativeCall, NativeError, NativeTable};
    use crate::papyrus::object::World;
    use crate::papyrus::test_vm::FakeHost;
    use crate::random::test_support::ScriptedRandom;

    let table = NativeTable::standard();
    for (script, function, args) in [
        ("Actor", "GetSitState", Vec::new()),
        (
            "ObjectReference",
            "IsFurnitureInUse",
            vec![Value::Bool(false)],
        ),
    ] {
        let native = table
            .get(&Name::new(script), &Name::new(function))
            .unwrap_or_else(|| panic!("{script}.{function} is not bound"));
        let (mut world, mut quests, mut effects, mut posts) =
            (World::default(), NoQuests, Vec::new(), Vec::new());
        let mut random = ScriptedRandom::silent();
        let mut call = NativeCall {
            self_value: Value::None,
            caller: &Name::new("T"),
            args: &args,
            calling_function: None,
            world: &mut world,
            host: &FakeHost::default(),
            quests: &mut quests,
            sounds: &mut NoSounds,
            effects: &mut effects,
            posts: &mut posts,
            random: &mut random,
            latent_token: crate::papyrus::LatentToken(0),
        };

        assert_eq!(
            native(&mut call).err(),
            Some(NativeError::NoSelf),
            "{function}"
        );
    }
}
