//! The inventory natives against the in-memory inventory: what they hand the host, what they
//! refuse before it, and what they log.

use super::inventory::player_call_line;
use crate::audio::test_support::SharedBuffer;
use crate::papyrus::effects::{HostInventoryError, InventoryHost, NoQuests};
use crate::papyrus::pex::Value as PexValue;
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{FunctionBuilder, boolean, func, id, int, none, script, string};
use crate::papyrus::test_vm::{
    FunctionExt, Harness, InventoryCall, REF, Scripts, host_form, identity, traces,
};

const PLAYER: &str = "player";
const ITEM: &str = "item";
const OTHER: &str = "other";
const ALL_NATIVES: [&str; 5] = [
    "AddItem",
    "RemoveItem",
    "RemoveAllItems",
    "EquipItem",
    "UnequipItem",
];

fn prop(name: &str) -> PexValue {
    id(&format!("::{name}_var"))
}

fn item() -> PexValue {
    prop("TheItem")
}

/// Arguments for `native` with the item (when it takes one), and the defaults of the rest.
fn args_for(native: &str, item: PexValue, count: i32, other: PexValue) -> Vec<PexValue> {
    match native {
        "AddItem" => vec![item, int(count), boolean(true)],
        "RemoveItem" => vec![item, int(count), boolean(true), other],
        "RemoveAllItems" => vec![other, boolean(false)],
        "EquipItem" | "UnequipItem" => vec![item, boolean(false), boolean(true)],
        _ => panic!("{native} is not an inventory native"),
    }
}

/// The script `T` (an `Actor` on [`REF`], which is not the player) running `body` on `OnInit`.
fn harness_with(body: FunctionBuilder) -> Harness {
    let mut builder = script("T").parent("Actor").function(body);
    for (name, ty) in [("TheItem", "Form"), ("TheOther", "ObjectReference")] {
        let variable = format!("::{name}_var");
        builder = builder
            .variable(&variable, ty, none())
            .auto_property(name, ty, &variable);
    }
    let mut harness = Harness::new(Scripts::with_base_types().add(builder));
    let properties = parse_properties(&format!(
        r#"[{{"name": "TheItem", "type": "object", "value": {{"form_key": "{ITEM}", "alias": -1}}}},
            {{"name": "TheOther", "type": "object", "value": {{"form_key": "{OTHER}", "alias": -1}}}}]"#
    ))
    .unwrap();
    harness.attach_with(REF, "T", &properties);
    harness.host.player = Some(host_form(PLAYER, "Actor"));
    harness
}

/// `native` called on the player with the given arguments, then a trace of `after`.
fn on_player(native: &str, args: Vec<PexValue>) -> FunctionBuilder {
    func("OnInit")
        .local("player", "Actor")
        .global_call("Game", "GetPlayer", "player", vec![])
        .method(native, id("player"), "::nonevar", args)
        .trace(string("after"))
}

fn on_self(native: &str, args: Vec<PexValue>) -> FunctionBuilder {
    func("OnInit")
        .method(native, id("self"), "::nonevar", args)
        .trace(string("after"))
}

fn run_logged(harness: &mut Harness, filter: &str) -> (Vec<String>, String) {
    let log = SharedBuffer::default();
    let _capture = log.capture(filter);
    let traced = traces(&harness.run());
    (traced, log.drain())
}

fn add(count: u32) -> InventoryCall {
    InventoryCall::Add {
        item: ITEM.to_owned(),
        count,
    }
}

#[test]
fn the_info_line_names_the_native_the_item_and_what_the_native_has_arguments_for() {
    assert_eq!(
        player_call_line("AddItem", "I1", Some(3), None),
        "AddItem on the player: item I1, count 3"
    );
    assert_eq!(
        player_call_line("RemoveItem", "I1", Some(-2), Some(true)),
        "RemoveItem on the player: item I1, count -2, transfer target present: yes"
    );
    assert_eq!(
        player_call_line("RemoveItem", "I1", Some(1), Some(false)),
        "RemoveItem on the player: item I1, count 1, transfer target present: no"
    );
    assert_eq!(
        player_call_line("EquipItem", "I1", None, None),
        "EquipItem on the player: item I1"
    );
}

#[test]
fn add_item_on_the_player_hands_the_host_the_item_and_the_count() {
    let mut harness = harness_with(on_player("AddItem", args_for("AddItem", item(), 3, none())));

    let traced = traces(&harness.run());

    assert_eq!(harness.quests.inventory_calls, [add(3)]);
    assert_eq!(traced, ["after"]);
    assert_eq!(harness.vm.machine().logged_error_count(), 0);
}

#[test]
fn remove_item_on_the_player_without_a_container_hands_the_host_the_item_and_the_count() {
    let mut harness = harness_with(on_player(
        "RemoveItem",
        args_for("RemoveItem", item(), 2, none()),
    ));

    harness.run();

    assert_eq!(
        harness.quests.inventory_calls,
        [InventoryCall::Remove {
            item: ITEM.to_owned(),
            count: 2
        }]
    );
    assert_eq!(harness.vm.machine().logged_error_count(), 0);
}

#[test]
fn equip_and_unequip_on_the_player_hand_the_host_the_item() {
    for (native, expected) in [
        ("EquipItem", InventoryCall::Equip(ITEM.to_owned())),
        ("UnequipItem", InventoryCall::Unequip(ITEM.to_owned())),
    ] {
        let mut harness = harness_with(on_player(native, args_for(native, item(), 1, none())));

        harness.run();

        assert_eq!(harness.quests.inventory_calls, [expected], "{native}");
        assert_eq!(harness.vm.machine().logged_error_count(), 0, "{native}");
    }
}

#[test]
fn every_native_on_another_form_is_refused_before_the_host_and_the_script_goes_on() {
    for native in ALL_NATIVES {
        let mut harness = harness_with(on_self(native, args_for(native, item(), 1, none())));

        let traced = traces(&harness.run());

        assert_eq!(harness.quests.inventory_calls, [], "{native}");
        assert_eq!(harness.vm.machine().logged_error_count(), 1, "{native}");
        assert_eq!(traced, ["after"], "{native}");
    }
}

#[test]
fn a_none_item_is_refused_before_the_host() {
    for native in ["AddItem", "RemoveItem", "EquipItem", "UnequipItem"] {
        let mut harness = harness_with(on_player(native, args_for(native, none(), 1, none())));

        harness.run();

        assert_eq!(harness.quests.inventory_calls, [], "{native}");
        assert_eq!(harness.vm.machine().logged_error_count(), 1, "{native}");
    }
}

#[test]
fn a_count_below_one_is_refused_before_the_host() {
    for native in ["AddItem", "RemoveItem"] {
        for count in [0, -1] {
            let mut harness =
                harness_with(on_player(native, args_for(native, item(), count, none())));

            harness.run();

            assert_eq!(harness.quests.inventory_calls, [], "{native} {count}");
            assert_eq!(
                harness.vm.machine().logged_error_count(),
                1,
                "{native} {count}"
            );
        }
    }
}

#[test]
fn removing_into_another_container_is_refused_and_the_items_stay() {
    let mut harness = harness_with(on_player(
        "RemoveItem",
        args_for("RemoveItem", item(), 1, prop("TheOther")),
    ));

    let traced = traces(&harness.run());

    assert_eq!(harness.quests.inventory_calls, []);
    assert_eq!(harness.vm.machine().logged_error_count(), 1);
    assert_eq!(traced, ["after"]);
}

#[test]
fn remove_all_items_is_refused_with_or_without_a_container_and_changes_nothing() {
    for other in [none(), prop("TheOther")] {
        let mut harness = harness_with(on_player(
            "RemoveAllItems",
            args_for("RemoveAllItems", none(), 1, other),
        ));

        let traced = traces(&harness.run());

        assert_eq!(harness.quests.inventory_calls, []);
        assert_eq!(harness.vm.machine().logged_error_count(), 1);
        assert_eq!(traced, ["after"]);
    }
}

#[test]
fn a_refusal_of_the_host_is_logged_and_the_script_goes_on() {
    for native in ["AddItem", "RemoveItem", "EquipItem", "UnequipItem"] {
        let mut harness = harness_with(on_player(native, args_for(native, item(), 1, none())));
        harness.quests.inventory_refusal = Some(HostInventoryError::NotHeld {
            form: ITEM.to_owned(),
        });

        let traced = traces(&harness.run());

        assert_eq!(harness.quests.inventory_calls.len(), 1, "{native}");
        assert_eq!(harness.vm.machine().logged_error_count(), 1, "{native}");
        assert_eq!(traced, ["after"], "{native}");
    }
}

#[test]
fn a_player_call_logs_one_info_line_with_the_raw_count() {
    let mut harness = harness_with(on_player(
        "AddItem",
        args_for("AddItem", item(), -1, none()),
    ));

    let (_, log) = run_logged(&mut harness, "openfo4::papyrus=info");

    let lines: Vec<_> = log
        .lines()
        .filter(|line| line.contains("on the player: item"))
        .collect();
    assert_eq!(lines.len(), 1, "{log}");
    assert!(lines[0].contains("INFO"), "{}", lines[0]);
    assert!(lines[0].contains("AddItem on the player: item item, count -1"));
}

#[test]
fn a_removal_names_whether_a_transfer_target_was_given() {
    for (other, expected) in [(none(), "no"), (prop("TheOther"), "yes")] {
        let mut harness = harness_with(on_player(
            "RemoveItem",
            args_for("RemoveItem", item(), 1, other),
        ));

        let (_, log) = run_logged(&mut harness, "openfo4::papyrus=info");

        let wanted = format!("transfer target present: {expected}");
        assert!(log.contains(&wanted), "{expected}: {log}");
    }
}

#[test]
fn a_call_on_another_form_logs_no_info_line_and_one_debug_line_naming_the_target() {
    let mut harness = harness_with(on_self("AddItem", args_for("AddItem", item(), 1, none())));
    let (_, info) = run_logged(&mut harness, "openfo4::papyrus=info");
    assert!(!info.contains("on the player: item"), "{info}");
    assert!(!info.contains("is not the player"), "{info}");

    let mut harness = harness_with(on_self("AddItem", args_for("AddItem", item(), 1, none())));
    let (_, debug) = run_logged(&mut harness, "openfo4::papyrus=debug");

    let lines: Vec<_> = debug
        .lines()
        .filter(|line| line.contains("is not the player"))
        .collect();
    assert_eq!(lines.len(), 1, "{debug}");
    assert!(lines[0].contains("DEBUG"), "{}", lines[0]);
    assert!(lines[0].contains(REF), "{}", lines[0]);
    assert!(!debug.contains("on the player: item"), "{debug}");
}

#[test]
fn a_none_item_logs_no_info_line() {
    let mut harness = harness_with(on_player("AddItem", args_for("AddItem", none(), 1, none())));

    let (_, log) = run_logged(&mut harness, "openfo4::papyrus=info");

    assert!(!log.contains("on the player: item"), "{log}");
}

#[test]
fn remove_all_items_logs_that_it_is_pending_a_source() {
    let mut harness = harness_with(on_player(
        "RemoveAllItems",
        args_for("RemoveAllItems", none(), 1, none()),
    ));

    let (_, log) = run_logged(&mut harness, "openfo4::papyrus=info");

    let lines: Vec<_> = log
        .lines()
        .filter(|line| line.contains("RemoveAllItems") && line.contains("pending a source"))
        .collect();
    assert!(!lines.is_empty(), "{log}");
    assert!(lines.iter().any(|line| line.contains("INFO")), "{log}");
}

#[test]
fn a_refused_remove_all_items_reaches_the_native_error_line_once_for_its_caller() {
    let mut body =
        func("OnInit")
            .local("player", "Actor")
            .global_call("Game", "GetPlayer", "player", vec![]);
    for _ in 0..2 {
        let args = args_for("RemoveAllItems", none(), 1, none());
        body = body.method("RemoveAllItems", id("player"), "::nonevar", args);
    }
    let mut harness = harness_with(body);

    let (_, log) = run_logged(&mut harness, "openfo4::papyrus=error");

    let lines: Vec<_> = log.lines().filter(|line| line.contains("ERROR")).collect();
    assert_eq!(lines.len(), 1, "{log}");
    for expected in [
        "ObjectReference.RemoveAllItems",
        "pending a source",
        "script=T",
        "function=OnInit",
    ] {
        assert!(lines[0].contains(expected), "{expected}: {}", lines[0]);
    }
}

#[test]
fn a_host_without_an_inventory_refuses_every_inventory_call() {
    let item = identity(ITEM);
    let refused = Err(HostInventoryError::NoInventory);

    assert_eq!(NoQuests.add_player_item(&item, 1), refused);
    assert_eq!(NoQuests.remove_player_item(&item, 1), refused);
    assert_eq!(NoQuests.equip_player_item(&item), refused);
    assert_eq!(NoQuests.unequip_player_item(&item), refused);
}
