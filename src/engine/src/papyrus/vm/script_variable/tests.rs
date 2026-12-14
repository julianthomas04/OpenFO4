use super::*;
use crate::papyrus::opcode::Opcode;
use crate::papyrus::properties::PropertyValue;
use crate::papyrus::test_pex::{ObjectBuilder, func, id, int, script};
use crate::papyrus::test_vm::{Harness, Scripts, identity};

/// `Guard` extends `Settler`, which declares the auto property `Work` and the plain variable
/// `count` starting at 3; `Guard` adds the auto property `IsGuard`, and its `OnInit` sets
/// `IsGuard` to 1.
fn guard_scripts() -> Scripts {
    Scripts::with_base_types()
        .add(
            script("Settler")
                .parent("ObjectReference")
                .variable("::Work_var", "Int", int(0))
                .auto_property("Work", "Int", "::Work_var")
                .variable("count", "Int", int(3)),
        )
        .add(
            script("Guard")
                .parent("Settler")
                .variable("::IsGuard_var", "Int", int(0))
                .auto_property("IsGuard", "Int", "::IsGuard_var")
                .function(func("OnInit").op(Opcode::Assign, [id("::IsGuard_var"), int(1)])),
        )
}

fn int_property(name: &str, value: i32) -> PropertyInput {
    PropertyInput {
        name: name.to_owned(),
        value: PropertyValue::Int(value),
    }
}

fn ask(
    harness: &mut Harness,
    attached: Option<&[PropertyInput]>,
    script: &str,
    variable: &str,
) -> ScriptVariable {
    harness
        .vm
        .script_variable(&identity("NPC"), attached, script, variable)
}

#[test]
fn a_running_script_answers_with_the_value_it_set() {
    let mut harness = Harness::new(guard_scripts());
    harness.attach_with("NPC", "Guard", &[int_property("IsGuard", 0)]);
    harness.run();

    let answer = ask(&mut harness, Some(&[]), "guard", "::isguard_VAR");

    assert_eq!(answer, ScriptVariable::Value(VariableValue::Int(1)));
}

#[test]
fn a_reference_not_drawn_yet_answers_with_its_attached_property_value() {
    let mut harness = Harness::new(guard_scripts());

    let answer = ask(
        &mut harness,
        Some(&[int_property("isguard", 7)]),
        "Guard",
        "::IsGuard_var",
    );

    assert_eq!(answer, ScriptVariable::Value(VariableValue::Int(7)));
}

#[test]
fn a_reference_not_drawn_yet_without_a_property_value_answers_with_the_declared_initial_value() {
    let mut harness = Harness::new(guard_scripts());

    let answer = ask(&mut harness, Some(&[]), "Guard", "::IsGuard_var");

    assert_eq!(answer, ScriptVariable::Value(VariableValue::Int(0)));
}

#[test]
fn a_variable_of_a_parent_script_is_found_through_the_child() {
    let mut harness = Harness::new(guard_scripts());

    let declared = ask(&mut harness, Some(&[]), "Guard", "count");
    let attached = ask(
        &mut harness,
        Some(&[int_property("Work", 5)]),
        "Guard",
        "::Work_var",
    );

    assert_eq!(declared, ScriptVariable::Value(VariableValue::Int(3)));
    assert_eq!(attached, ScriptVariable::Value(VariableValue::Int(5)));
}

#[test]
fn a_script_attached_to_quest_aliases_is_unknown() {
    let alias_script: ObjectBuilder = script("DoorAliasScript")
        .parent("ReferenceAlias")
        .variable("::Open_var", "Int", int(0))
        .auto_property("Open", "Int", "::Open_var");
    let scripts = guard_scripts()
        .add(script("ReferenceAlias").parent("ScriptObject"))
        .add(alias_script);
    let mut harness = Harness::new(scripts);

    let answer = ask(&mut harness, None, "DoorAliasScript", "::Open_var");

    assert_eq!(
        answer,
        ScriptVariable::Unknown(UnknownVariable::NotAttachedToReferences)
    );
}

#[test]
fn a_property_value_naming_a_quest_alias_is_unknown() {
    let scripts = Scripts::with_base_types().add(
        script("Linked")
            .parent("ObjectReference")
            .variable(
                "::Target_var",
                "ObjectReference",
                crate::papyrus::test_pex::none(),
            )
            .auto_property("Target", "ObjectReference", "::Target_var"),
    );
    let mut harness = Harness::new(scripts);
    let alias_value = PropertyInput {
        name: "Target".to_owned(),
        value: PropertyValue::Object {
            form: "000ABC:Fallout4.esm".to_owned(),
            alias: Some(2),
        },
    };

    let answer = ask(&mut harness, Some(&[alias_value]), "Linked", "::Target_var");

    assert_eq!(answer, ScriptVariable::Unknown(UnknownVariable::AliasValue));
}

#[test]
fn a_script_that_cannot_be_loaded_is_unknown() {
    let mut harness = Harness::new(guard_scripts());

    let answer = ask(&mut harness, Some(&[]), "NoSuchScript", "::X_var");

    assert_eq!(
        answer,
        ScriptVariable::Unknown(UnknownVariable::NotLinkable)
    );
}

#[test]
fn a_wrong_variable_or_a_script_the_reference_does_not_carry_is_not_found() {
    let mut harness = Harness::new(guard_scripts());

    let wrong_variable = ask(&mut harness, Some(&[]), "Guard", "::IsWorker_var");
    let not_carried = ask(&mut harness, None, "Guard", "::IsGuard_var");

    assert_eq!(wrong_variable, ScriptVariable::NotFound);
    assert_eq!(not_carried, ScriptVariable::NotFound);
}

#[test]
fn a_form_value_is_answered_by_its_key() {
    let scripts = Scripts::with_base_types().add(
        script("Linked")
            .parent("ObjectReference")
            .variable(
                "::Target_var",
                "ObjectReference",
                crate::papyrus::test_pex::none(),
            )
            .auto_property("Target", "ObjectReference", "::Target_var"),
    );
    let mut harness = Harness::new(scripts);
    let target = PropertyInput {
        name: "Target".to_owned(),
        value: PropertyValue::Object {
            form: "000ABC:Fallout4.esm".to_owned(),
            alias: None,
        },
    };

    let answer = ask(&mut harness, Some(&[target]), "Linked", "::Target_var");

    assert_eq!(
        answer,
        ScriptVariable::Value(VariableValue::Form("000ABC:Fallout4.esm".to_owned()))
    );
}
