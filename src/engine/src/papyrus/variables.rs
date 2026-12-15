//! A read-only view of the variables of the script instances, for conditions the quest system
//! evaluates during a native call.

use super::effects::{HostIdentity, VariableReader};
use super::name::Name;
use super::object::{Instance, World};
use super::value::Value;

/// Reads the variables of the instances in a [`World`]. A script with no instance answers `None`
/// (no starting value is made up), and so does a variable that is not an Int, Float or Bool.
pub(crate) struct WorldVariables<'a> {
    world: &'a World,
}

impl<'a> WorldVariables<'a> {
    pub fn new(world: &'a World) -> Self {
        Self { world }
    }

    fn instances_of(&self, form: &HostIdentity) -> impl Iterator<Item = &Instance> {
        let attached = self
            .world
            .forms
            .find(form)
            .map_or_default(|handle| self.world.forms.get(handle).attached.as_slice());
        attached
            .iter()
            .filter_map(|&id| self.world.instances.get(id))
    }
}

fn number(instance: &Instance, variable: &Name) -> Option<f32> {
    let slot = instance
        .class
        .variables
        .iter()
        .rposition(|declared| declared.name == *variable)?;
    match instance.variables[slot] {
        #[allow(
            clippy::cast_precision_loss,
            reason = "a condition compares numbers as f32, as the game does"
        )]
        Value::Int(value) => Some(value as f32),
        Value::Float(value) => Some(value),
        Value::Bool(value) => Some(f32::from(u8::from(value))),
        _ => None,
    }
}

impl VariableReader for WorldVariables<'_> {
    fn quest_variable(&self, quest: &HostIdentity, variable: &str) -> Option<f32> {
        let variable = Name::new(variable);
        self.instances_of(quest)
            .find_map(|instance| number(instance, &variable))
    }

    fn reference_variable(
        &self,
        reference: &HostIdentity,
        script: &str,
        variable: &str,
    ) -> Option<f32> {
        let (script, variable) = (Name::new(script), Name::new(variable));
        self.instances_of(reference)
            .filter(|instance| instance.class.name == script)
            .find_map(|instance| number(instance, &variable))
    }
}

#[cfg(test)]
mod tests {
    use super::WorldVariables;
    use crate::papyrus::effects::VariableReader;
    use crate::papyrus::test_pex::{boolean, float, int, script, string};
    use crate::papyrus::test_vm::{Harness, REF, Scripts, identity};

    fn harness() -> Harness {
        let first = script("First")
            .parent("ObjectReference")
            .variable("count", "Int", int(3))
            .variable("ratio", "Float", float(1.5))
            .variable("flag", "Bool", boolean(true))
            .variable("name", "String", string("x"));
        let second = script("Second")
            .parent("ObjectReference")
            .variable("count", "Int", int(9));
        let mut harness = Harness::new(Scripts::with_base_types().add(first).add(second));
        harness.attach(REF, "First");
        harness.attach(REF, "Second");
        harness
    }

    #[test]
    fn int_float_and_bool_variables_answer_as_numbers_and_others_as_none() {
        let harness = harness();
        let variables = WorldVariables::new(&harness.vm.machine().world);
        let on = |script, variable| variables.reference_variable(&identity(REF), script, variable);

        assert_eq!(on("First", "count"), Some(3.0));
        assert_eq!(on("First", "ratio"), Some(1.5));
        assert_eq!(on("First", "flag"), Some(1.0));
        assert_eq!(on("First", "name"), None);
        assert_eq!(on("First", "missing"), None);
    }

    #[test]
    fn two_scripts_with_one_variable_name_are_told_apart_by_the_script_name() {
        let harness = harness();
        let variables = WorldVariables::new(&harness.vm.machine().world);

        assert_eq!(
            variables.reference_variable(&identity(REF), "second", "COUNT"),
            Some(9.0)
        );
        assert_eq!(
            variables.reference_variable(&identity(REF), "First", "count"),
            Some(3.0)
        );
    }

    #[test]
    fn a_script_without_an_instance_or_an_unknown_form_answers_none() {
        let harness = harness();
        let variables = WorldVariables::new(&harness.vm.machine().world);

        assert_eq!(
            variables.reference_variable(&identity(REF), "Third", "count"),
            None
        );
        assert_eq!(variables.quest_variable(&identity("nobody"), "count"), None);
    }

    #[test]
    fn a_quest_variable_is_found_on_any_script_attached_to_the_quest() {
        let harness = harness();
        let variables = WorldVariables::new(&harness.vm.machine().world);

        assert_eq!(variables.quest_variable(&identity(REF), "ratio"), Some(1.5));
    }
}
