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

// Attack tests of fix round 2 (review of 93ab71f..d0c19e8). The ignored ones demonstrate open
// defects and pass once those are fixed.

#[test]
fn asking_attaches_nothing_and_runs_nothing_so_a_later_attach_still_runs_its_oninit() {
    let mut harness = Harness::new(guard_scripts());

    let answer = ask(
        &mut harness,
        Some(&[int_property("IsGuard", 7)]),
        "Guard",
        "::IsGuard_var",
    );
    let effects = harness.run();
    let stats = harness.vm.stats();
    harness.attach_with("NPC", "Guard", &[int_property("IsGuard", 7)]);
    harness.run();

    assert_eq!(answer, ScriptVariable::Value(VariableValue::Int(7)));
    assert_eq!(effects, []);
    assert_eq!((stats.instances, stats.stacks_alive), (0, 0));
    assert_eq!(
        harness.variable("NPC", "Guard", "::IsGuard_var"),
        Value::Int(1)
    );
}

#[test]
fn a_variable_a_child_declares_again_answers_with_the_childs_own() {
    let scripts = guard_scripts().add(script("Shadow").parent("Settler").variable(
        "count",
        "Int",
        int(9),
    ));
    let mut harness = Harness::new(scripts);

    let child = ask(&mut harness, Some(&[]), "Shadow", "count");
    let parent = ask(&mut harness, Some(&[]), "Settler", "count");

    assert_eq!(child, ScriptVariable::Value(VariableValue::Int(9)));
    assert_eq!(parent, ScriptVariable::Value(VariableValue::Int(3)));
}

#[test]
fn two_scripts_on_one_reference_with_the_same_variable_each_answer_their_own() {
    let scripts = guard_scripts().add(script("Other").parent("ObjectReference").variable(
        "::IsGuard_var",
        "Int",
        int(5),
    ));
    let mut harness = Harness::new(scripts);
    harness.attach_with("NPC", "Guard", &[]);
    harness.attach_with("NPC", "Other", &[]);
    harness.run();

    let guard = ask(&mut harness, Some(&[]), "GUARD", "::isguard_var");
    let other = ask(&mut harness, Some(&[]), "other", "::IsGuard_VAR");

    assert_eq!(guard, ScriptVariable::Value(VariableValue::Int(1)));
    assert_eq!(other, ScriptVariable::Value(VariableValue::Int(5)));
}

#[test]
fn the_property_name_is_not_the_name_of_its_backing_variable() {
    let mut harness = Harness::new(guard_scripts());

    let answer = ask(
        &mut harness,
        Some(&[int_property("IsGuard", 7)]),
        "Guard",
        "IsGuard",
    );

    assert_eq!(answer, ScriptVariable::NotFound);
}

/// An array variable has no host value, set or not: the stated contract answers `Unknown`.
#[test]
fn an_array_variable_is_unknown_even_before_it_is_set() {
    let scripts = Scripts::with_base_types().add(
        script("Lists")
            .parent("ObjectReference")
            .variable("::Ids_var", "Int[]", crate::papyrus::test_pex::none())
            .auto_property("Ids", "Int[]", "::Ids_var"),
    );
    let mut harness = Harness::new(scripts);

    let answer = ask(&mut harness, Some(&[]), "Lists", "::Ids_var");

    assert_eq!(answer, ScriptVariable::Unknown(UnknownVariable::Composite));
}

/// A form given to an Int property is no Int: answering it as a form is a value of the wrong
/// type for the variable asked about.
#[test]
fn a_form_given_to_an_int_property_is_not_answered_as_a_form() {
    let mut harness = Harness::new(guard_scripts());
    let wrong = PropertyInput {
        name: "IsGuard".to_owned(),
        value: PropertyValue::Object {
            form: "000ABC:Fallout4.esm".to_owned(),
            alias: None,
        },
    };

    let answer = ask(&mut harness, Some(&[wrong]), "Guard", "::IsGuard_var");

    assert!(
        !matches!(answer, ScriptVariable::Value(VariableValue::Form(_))),
        "{answer:?}"
    );
}

#[test]
fn asking_about_a_form_property_makes_the_form_known_to_no_one() {
    let scripts = Scripts::with_base_types().add(
        script("Linked")
            .parent("ObjectReference")
            .variable("::Target_var", "Actor", crate::papyrus::test_pex::none())
            .auto_property("Target", "Actor", "::Target_var"),
    );
    let mut harness = Harness::new(scripts);
    let target = PropertyInput {
        name: "Target".to_owned(),
        value: PropertyValue::Object {
            form: "000ABC:Fallout4.esm".to_owned(),
            alias: None,
        },
    };

    ask(&mut harness, Some(&[target]), "Linked", "::Target_var");

    let forms = &harness.vm.machine().world.forms;
    assert_eq!(forms.find(&identity("000ABC:Fallout4.esm")), None);
}

// Attack tests of fix round 3 (review of 0d7f156..0aecc4d).

/// Asking about a property declared as a script type loads only the asked script: not the
/// declared type's script, which an attach would load to learn the form's native type.
#[test]
fn asking_about_a_property_of_a_script_type_loads_only_the_asked_script() {
    let scripts = Scripts::with_base_types()
        .add(script("Quest").parent("ScriptObject"))
        .add(script("MainQuestScript").parent("Quest"))
        .add(
            script("Linked")
                .parent("ObjectReference")
                .variable(
                    "::Owner_var",
                    "MainQuestScript",
                    crate::papyrus::test_pex::none(),
                )
                .auto_property("Owner", "MainQuestScript", "::Owner_var"),
        );
    let mut harness = Harness::new(scripts);
    let owner = PropertyInput {
        name: "Owner".to_owned(),
        value: PropertyValue::Object {
            form: "000ABC:Fallout4.esm".to_owned(),
            alias: None,
        },
    };

    let answer = ask(&mut harness, Some(&[owner]), "Linked", "::Owner_var");

    assert_eq!(
        answer,
        ScriptVariable::Value(VariableValue::Form("000ABC:Fallout4.esm".to_owned()))
    );
    assert!(harness.vm.is_known("Linked"));
    assert!(!harness.vm.is_known("MainQuestScript"));
}

/// An object variable whose property the reference leaves empty answers None, and a property
/// of the parent script set on the child's attachment answers through the child.
#[test]
fn an_empty_object_property_is_none_and_a_parent_property_counts_on_the_child() {
    let scripts = guard_scripts().add(
        script("Linked")
            .parent("Guard")
            .variable(
                "::Target_var",
                "ObjectReference",
                crate::papyrus::test_pex::none(),
            )
            .auto_property("Target", "ObjectReference", "::Target_var"),
    );
    let mut harness = Harness::new(scripts);
    let attached = [
        PropertyInput {
            name: "Target".to_owned(),
            value: PropertyValue::None,
        },
        int_property("work", 4),
    ];

    let target = ask(&mut harness, Some(&attached), "Linked", "::Target_var");
    let work = ask(&mut harness, Some(&attached), "Linked", "::WORK_var");

    assert_eq!(target, ScriptVariable::Value(VariableValue::None));
    assert_eq!(work, ScriptVariable::Value(VariableValue::Int(4)));
}

#[test]
fn a_scalar_of_another_type_than_the_variable_is_a_type_mismatch_and_none_is_its_default() {
    let mut harness = Harness::new(guard_scripts());
    let given = |value: PropertyValue| PropertyInput {
        name: "IsGuard".to_owned(),
        value,
    };

    let answers: Vec<ScriptVariable> = [
        PropertyValue::Float(1.0),
        PropertyValue::Bool(true),
        PropertyValue::String("1".to_owned()),
        PropertyValue::None,
    ]
    .into_iter()
    .map(|value| {
        ask(
            &mut harness,
            Some(&[given(value)]),
            "Guard",
            "::IsGuard_var",
        )
    })
    .collect();

    let mismatch = ScriptVariable::Unknown(UnknownVariable::TypeMismatch);
    assert_eq!(
        answers,
        [
            mismatch.clone(),
            mismatch.clone(),
            mismatch,
            ScriptVariable::Value(VariableValue::Int(0)),
        ]
    );
}
