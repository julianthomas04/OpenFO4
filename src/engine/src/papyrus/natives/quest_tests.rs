//! The quest, alias and global variable natives against the in-memory quest system.

use crate::papyrus::opcode::Opcode;
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{ObjectBuilder, boolean, float, func, id, int, none, script};
use crate::papyrus::test_vm::{
    FakeContent, FakeObjective, FunctionExt, Harness, REF, Scripts, host_form, traces,
};
use crate::papyrus::value::Value;

const QUEST: &str = "q";
const ALIAS: &str = "q#alias1";
const COLLECTION: &str = "q#alias2";
const LOCATION: &str = "q#alias3";
const GLOBAL: &str = "g";

/// The script `T` on [`REF`], with `OnInit` = `body` and the quest, the three aliases and the
/// global as properties; `result` is a `Var` the test reads back.
fn user(body: crate::papyrus::test_pex::FunctionBuilder) -> ObjectBuilder {
    let mut builder = script("T")
        .parent("ObjectReference")
        .variable("result", "Var", none())
        .function(body);
    for (name, ty) in [
        ("TheQuest", "Quest"),
        ("TheAlias", "ReferenceAlias"),
        ("TheCollection", "RefCollectionAlias"),
        ("TheLocation", "LocationAlias"),
        ("TheGlobal", "GlobalVariable"),
        ("TheSpot", "Location"),
    ] {
        let variable = format!("::{name}_var");
        builder = builder
            .variable(&variable, ty, none())
            .auto_property(name, ty, &variable);
    }
    builder
}

fn harness(body: crate::papyrus::test_pex::FunctionBuilder) -> Harness {
    let mut harness = Harness::new(Scripts::with_base_types().add(user(body)));
    let properties = parse_properties(&format!(
        r#"[{{"name": "TheQuest", "type": "object", "value": {{"form_key": "{QUEST}", "alias": -1}}}},
            {{"name": "TheAlias", "type": "object", "value": {{"form_key": "{ALIAS}", "alias": -1}}}},
            {{"name": "TheCollection", "type": "object", "value": {{"form_key": "{COLLECTION}", "alias": -1}}}},
            {{"name": "TheLocation", "type": "object", "value": {{"form_key": "{LOCATION}", "alias": -1}}}},
            {{"name": "TheGlobal", "type": "object", "value": {{"form_key": "{GLOBAL}", "alias": -1}}}},
            {{"name": "TheSpot", "type": "object", "value": {{"form_key": "spot", "alias": -1}}}}]"#
    ))
    .unwrap();
    harness.attach_with(REF, "T", &properties);
    harness
}

/// A harness whose quest system knows the quest, three empty aliases and the global.
fn harness_with_quests(body: crate::papyrus::test_pex::FunctionBuilder) -> Harness {
    let mut harness = harness(body);
    harness.quests.add_quest(QUEST);
    harness
        .quests
        .add_alias(QUEST, 1, FakeContent::Reference(None));
    harness
        .quests
        .add_alias(QUEST, 2, FakeContent::Collection(Vec::new()));
    harness
        .quests
        .add_alias(QUEST, 3, FakeContent::Location(None));
    harness.quests.globals.insert(GLOBAL.into(), 1.0);
    harness
}

fn prop(name: &str) -> crate::papyrus::pex::Value {
    id(&format!("::{name}_var"))
}

fn key_of(harness: &Harness, value: &Value) -> String {
    let object = value.as_object().expect("an object");
    harness.vm.machine().world.identity(object.form).key.clone()
}

#[test]
fn start_returns_the_host_answer_and_a_later_is_running_in_the_same_function_sees_it() {
    let body = func("OnInit")
        .local("before", "Bool")
        .local("started", "Bool")
        .local("after", "Bool")
        .method("IsRunning", prop("TheQuest"), "before", vec![])
        .method("Start", prop("TheQuest"), "started", vec![])
        .method("IsRunning", prop("TheQuest"), "after", vec![])
        .trace(id("before"))
        .trace(id("started"))
        .trace(id("after"));
    let mut harness = harness_with_quests(body);

    let traced = traces(&harness.run());

    assert_eq!(traced, ["False", "True", "True"]);
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn start_answers_false_when_the_quest_system_refuses_it() {
    let body = func("OnInit")
        .local("started", "Bool")
        .method("Start", prop("TheQuest"), "started", vec![])
        .trace(id("started"));
    let mut harness = harness_with_quests(body);
    harness.quests.unstartable.insert(QUEST.into());

    let traced = traces(&harness.run());

    assert_eq!(traced, ["False"]);
    assert_eq!(harness.vm.stats().errors, 0);
    assert!(!harness.quests.quests[QUEST].running);
}

#[test]
fn set_stage_then_get_stage_and_get_stage_done_in_one_function_see_the_new_stage() {
    let body = func("OnInit")
        .local("stage_before", "Int")
        .local("done_before", "Bool")
        .local("set", "Bool")
        .local("stage_after", "Int")
        .local("done_after", "Bool")
        .method(
            "GetCurrentStageID",
            prop("TheQuest"),
            "stage_before",
            vec![],
        )
        .method(
            "IsStageDone",
            prop("TheQuest"),
            "done_before",
            vec![int(10)],
        )
        .method("SetCurrentStageID", prop("TheQuest"), "set", vec![int(10)])
        .method("GetCurrentStageID", prop("TheQuest"), "stage_after", vec![])
        .method("IsStageDone", prop("TheQuest"), "done_after", vec![int(10)])
        .trace(id("stage_before"))
        .trace(id("done_before"))
        .trace(id("set"))
        .trace(id("stage_after"))
        .trace(id("done_after"));
    let mut harness = harness_with_quests(body);

    let traced = traces(&harness.run());

    assert_eq!(traced, ["0", "False", "True", "10", "True"]);
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn objective_natives_pass_every_argument_to_the_host() {
    let body = func("OnInit")
        .local("displayed", "Bool")
        .local("completed", "Bool")
        .method(
            "SetObjectiveDisplayed",
            prop("TheQuest"),
            "::nonevar",
            vec![int(5), boolean(true), boolean(false)],
        )
        .method(
            "SetObjectiveCompleted",
            prop("TheQuest"),
            "::nonevar",
            vec![int(5), boolean(true)],
        )
        .method(
            "IsObjectiveDisplayed",
            prop("TheQuest"),
            "displayed",
            vec![int(5)],
        )
        .method(
            "IsObjectiveCompleted",
            prop("TheQuest"),
            "completed",
            vec![int(5)],
        )
        .trace(id("displayed"))
        .trace(id("completed"));
    let mut harness = harness_with_quests(body);
    harness
        .quests
        .quests
        .get_mut(QUEST)
        .unwrap()
        .objectives
        .insert(5, FakeObjective::default());

    let traced = traces(&harness.run());

    assert_eq!(traced, ["True", "True"]);
    assert_eq!(
        harness.quests.quests[QUEST].objectives[&5],
        FakeObjective {
            displayed: true,
            completed: true,
            failed: false
        }
    );
}

/// `ForceRefTo(Game.GetPlayer())`, then `result = GetReference() as Actor`.
fn force_the_player_then_read_it_as_an_actor() -> crate::papyrus::test_pex::FunctionBuilder {
    func("OnInit")
        .local("player", "Actor")
        .local("held", "ObjectReference")
        .local("actor", "Actor")
        .global_call("Game", "GetPlayer", "player", vec![])
        .method(
            "ForceRefTo",
            prop("TheAlias"),
            "::nonevar",
            vec![id("player")],
        )
        .method("GetReference", prop("TheAlias"), "held", vec![])
        .op(Opcode::Cast, [id("actor"), id("held")])
        .op(Opcode::Assign, [id("result"), id("actor")])
}

#[test]
fn force_ref_to_then_get_reference_returns_the_typed_actor_so_a_cast_to_actor_succeeds() {
    let mut harness = harness_with_quests(force_the_player_then_read_it_as_an_actor());
    harness.host.player = Some(host_form("player", "Actor"));

    harness.run();

    let result = harness.variable(REF, "T", "result");
    assert_eq!(key_of(&harness, &result), "player");
    assert_eq!(
        harness.quests.aliases[ALIAS].1,
        FakeContent::Reference(Some(host_form("player", "Actor"))),
        "the reference reaches the host with its type"
    );
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn get_reference_of_a_filled_alias_is_typed_by_the_host_so_a_cast_to_actor_succeeds() {
    let body = func("OnInit")
        .local("held", "ObjectReference")
        .local("actor", "Actor")
        .method("GetReference", prop("TheAlias"), "held", vec![])
        .op(Opcode::Cast, [id("actor"), id("held")])
        .op(Opcode::Assign, [id("result"), id("actor")]);
    let mut harness = harness_with_quests(body);
    harness.quests.aliases.get_mut(ALIAS).unwrap().1 =
        FakeContent::Reference(Some(host_form("npc", "Actor")));

    harness.run();

    let result = harness.variable(REF, "T", "result");
    assert_eq!(key_of(&harness, &result), "npc");
}

fn read_then_clear_then_read_again() -> crate::papyrus::test_pex::FunctionBuilder {
    func("OnInit")
        .local("held", "ObjectReference")
        .local("cleared", "ObjectReference")
        .method("GetReference", prop("TheAlias"), "held", vec![])
        .method("Clear", prop("TheAlias"), "::nonevar", vec![])
        .method("GetReference", prop("TheAlias"), "cleared", vec![])
        .op(Opcode::Assign, [id("result"), id("held")])
        .trace(id("cleared"))
}

#[test]
fn get_reference_of_an_empty_alias_is_none() {
    let mut harness = harness_with_quests(read_then_clear_then_read_again());

    let traced = traces(&harness.run());

    assert_eq!(traced, ["None"]);
    assert_eq!(harness.variable(REF, "T", "result"), Value::None);
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn clear_empties_a_filled_alias_after_it_was_read() {
    let mut harness = harness_with_quests(read_then_clear_then_read_again());
    harness.quests.aliases.get_mut(ALIAS).unwrap().1 =
        FakeContent::Reference(Some(host_form("npc", "Actor")));

    let traced = traces(&harness.run());

    assert_eq!(traced, ["None"]);
    let held = harness.variable(REF, "T", "result");
    assert_eq!(key_of(&harness, &held), "npc");
    assert_eq!(
        harness.quests.aliases[ALIAS].1,
        FakeContent::Reference(None)
    );
}

#[test]
fn add_ref_then_get_count_and_get_at_see_the_added_ref_within_the_same_run() {
    let body = func("OnInit")
        .local("player", "Actor")
        .local("before", "Int")
        .local("after", "Int")
        .local("index", "Int")
        .local("held", "ObjectReference")
        .global_call("Game", "GetPlayer", "player", vec![])
        .method("GetCount", prop("TheCollection"), "before", vec![])
        .method(
            "AddRef",
            prop("TheCollection"),
            "::nonevar",
            vec![id("player")],
        )
        .method("GetCount", prop("TheCollection"), "after", vec![])
        .method("Find", prop("TheCollection"), "index", vec![id("player")])
        .method("GetAt", prop("TheCollection"), "held", vec![int(0)])
        .op(Opcode::Assign, [id("result"), id("held")])
        .trace(id("before"))
        .trace(id("after"))
        .trace(id("index"));
    let mut harness = harness_with_quests(body);
    harness.host.player = Some(host_form("player", "Actor"));

    let traced = traces(&harness.run());

    assert_eq!(traced, ["0", "1", "0"]);
    let held = harness.variable(REF, "T", "result");
    assert_eq!(key_of(&harness, &held), "player");
    assert_eq!(
        harness.quests.aliases[COLLECTION].1,
        FakeContent::Collection(vec![host_form("player", "Actor")])
    );
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn remove_ref_and_remove_all_empty_a_collection_and_find_answers_minus_one_for_an_absent_ref() {
    let body = func("OnInit")
        .local("player", "Actor")
        .local("index", "Int")
        .local("count", "Int")
        .global_call("Game", "GetPlayer", "player", vec![])
        .method(
            "AddRef",
            prop("TheCollection"),
            "::nonevar",
            vec![id("player")],
        )
        .method(
            "RemoveRef",
            prop("TheCollection"),
            "::nonevar",
            vec![id("player")],
        )
        .method("Find", prop("TheCollection"), "index", vec![id("player")])
        .method(
            "AddRef",
            prop("TheCollection"),
            "::nonevar",
            vec![id("player")],
        )
        .method("RemoveAll", prop("TheCollection"), "::nonevar", vec![])
        .method("GetCount", prop("TheCollection"), "count", vec![])
        .trace(id("index"))
        .trace(id("count"));
    let mut harness = harness_with_quests(body);
    harness.host.player = Some(host_form("player", "Actor"));

    let traced = traces(&harness.run());

    assert_eq!(traced, ["-1", "0"]);
}

#[test]
fn a_location_alias_holds_the_forced_location_until_it_is_cleared() {
    let body = func("OnInit")
        .local("forced", "Location")
        .local("cleared", "Location")
        .method(
            "ForceLocationTo",
            prop("TheLocation"),
            "::nonevar",
            vec![prop("TheSpot")],
        )
        .method("GetLocation", prop("TheLocation"), "forced", vec![])
        .method("Clear", prop("TheLocation"), "::nonevar", vec![])
        .method("GetLocation", prop("TheLocation"), "cleared", vec![])
        .op(Opcode::Assign, [id("result"), id("forced")])
        .trace(id("cleared"));
    let mut harness = harness_with_quests(body);

    let traced = traces(&harness.run());

    assert_eq!(traced, ["None"]);
    let forced = harness.variable(REF, "T", "result");
    assert_eq!(key_of(&harness, &forced), "spot");
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn the_owning_quest_of_an_alias_and_the_alias_of_a_quest_are_typed_forms() {
    let body = func("OnInit")
        .local("alias", "Alias")
        .local("collection", "RefCollectionAlias")
        .local("quest", "Quest")
        .local("running", "Bool")
        .method("GetAlias", prop("TheQuest"), "alias", vec![int(2)])
        .op(Opcode::Cast, [id("collection"), id("alias")])
        .method("GetOwningQuest", id("collection"), "quest", vec![])
        .method("Start", id("quest"), "running", vec![])
        .trace(id("running"));
    let mut harness = harness_with_quests(body);

    let traced = traces(&harness.run());

    assert_eq!(traced, ["True"]);
    assert!(harness.quests.quests[QUEST].running);
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn a_global_set_then_read_in_the_same_function_sees_the_new_value() {
    let body = func("OnInit")
        .local("value", "Float")
        .method("SetValue", prop("TheGlobal"), "::nonevar", vec![float(2.5)])
        .method("GetValue", prop("TheGlobal"), "value", vec![])
        .op(Opcode::Assign, [id("result"), id("value")]);
    let mut harness = harness_with_quests(body);

    harness.run();

    assert_eq!(harness.variable(REF, "T", "result"), Value::Float(2.5));
    assert_eq!(harness.quests.globals[GLOBAL], 2.5);
    assert_eq!(harness.vm.stats().errors, 0);
}

fn unknown_quest_body() -> crate::papyrus::test_pex::FunctionBuilder {
    func("OnInit")
        .local("first", "Bool")
        .local("second", "Bool")
        .local("stage", "Int")
        .method("IsRunning", prop("TheQuest"), "first", vec![])
        .method("IsRunning", prop("TheQuest"), "second", vec![])
        .method("GetCurrentStageID", prop("TheQuest"), "stage", vec![])
        .trace(id("first"))
        .trace(id("second"))
        .trace(id("stage"))
}

#[test]
fn an_unknown_quest_answers_the_default_and_logs_once_per_function() {
    let mut harness = harness(unknown_quest_body());

    let traced = traces(&harness.run());

    assert_eq!(traced, ["False", "False", "0"]);
    assert_eq!(harness.vm.stats().errors, 3);
    assert_eq!(harness.vm.machine().logged_error_count(), 2);
}

#[test]
fn a_run_without_a_quest_system_answers_unknown_form_defaults() {
    let mut harness = harness(unknown_quest_body());
    harness.quests.add_quest(QUEST).running = true;

    let effects = harness.vm.run_with_budget(
        0.0,
        &mut crate::papyrus::InstructionBudget::new(crate::papyrus::test_vm::AMPLE_BUDGET),
        &harness.host,
    );

    assert_eq!(traces(&effects), ["False", "False", "0"]);
    assert_eq!(harness.vm.stats().errors, 3);
}

#[test]
fn an_actor_first_returned_as_a_plain_reference_is_an_actor_once_the_host_returns_it_typed() {
    let body = func("OnInit")
        .local("weak", "ObjectReference")
        .local("strong", "ObjectReference")
        .local("actor", "Actor")
        .method("GetReference", prop("TheAlias"), "weak", vec![])
        .method("GetAt", prop("TheCollection"), "strong", vec![int(0)])
        .op(Opcode::Cast, [id("actor"), id("strong")])
        .op(Opcode::Assign, [id("result"), id("actor")]);
    let mut harness = harness_with_quests(body);
    harness.quests.aliases.get_mut(ALIAS).unwrap().1 =
        FakeContent::Reference(Some(host_form("npc", "ObjectReference")));
    harness.quests.aliases.get_mut(COLLECTION).unwrap().1 =
        FakeContent::Collection(vec![host_form("npc", "Actor")]);

    harness.run();

    let result = harness.variable(REF, "T", "result");
    assert_eq!(key_of(&harness, &result), "npc");
}

#[test]
fn find_on_an_alias_the_quest_system_refuses_answers_minus_one_without_a_script_error() {
    let body = func("OnInit")
        .local("player", "Actor")
        .local("index", "Int")
        .global_call("Game", "GetPlayer", "player", vec![])
        .method("Find", prop("TheCollection"), "index", vec![id("player")])
        .trace(id("index"));
    let mut harness = harness_with_quests(body);
    harness.quests.aliases.get_mut(COLLECTION).unwrap().1 = FakeContent::Reference(None);
    harness.host.player = Some(host_form("player", "Actor"));

    let traced = traces(&harness.run());

    assert_eq!(traced, ["-1"]);
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn set_active_then_is_active_in_the_same_function_reaches_the_quest_system() {
    let body = func("OnInit")
        .local("active", "Bool")
        .method(
            "SetActive",
            prop("TheQuest"),
            "::nonevar",
            vec![boolean(true)],
        )
        .method("IsActive", prop("TheQuest"), "active", vec![])
        .trace(id("active"));
    let mut harness = harness_with_quests(body);

    let traced = traces(&harness.run());

    assert_eq!(traced, ["True"]);
    assert!(harness.quests.quests[QUEST].active);
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn force_ref_to_none_empties_the_alias_so_get_reference_answers_none() {
    let body = func("OnInit")
        .local("held", "ObjectReference")
        .method("ForceRefTo", prop("TheAlias"), "::nonevar", vec![none()])
        .method("GetReference", prop("TheAlias"), "held", vec![])
        .trace(id("held"));
    let mut harness = harness_with_quests(body);
    harness.quests.aliases.get_mut(ALIAS).unwrap().1 =
        FakeContent::Reference(Some(host_form("npc", "Actor")));

    let traced = traces(&harness.run());

    assert_eq!(traced, ["None"]);
    assert_eq!(
        harness.quests.aliases[ALIAS].1,
        FakeContent::Reference(None)
    );
    assert_eq!(harness.vm.stats().errors, 0);
}
