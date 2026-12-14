//! Reading one variable of a script on a reference, for engine code that asks what a script holds
//! (package condition function 660, `GetVMScriptVariable`), without running anything.

use std::rc::Rc;

use super::ScriptVm;
use crate::papyrus::class::ScriptClass;
use crate::papyrus::effects::HostIdentity;
use crate::papyrus::name::Name;
use crate::papyrus::properties::{PropertyInput, PropertyValue};
use crate::papyrus::types::TypeRef;
use crate::papyrus::value::Value;

/// The native type every script attached to a placed reference extends.
const REFERENCE_TYPE: &str = "ObjectReference";

/// The answer to "the value of variable `v` of script `s` on reference `r`".
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptVariable {
    /// What the variable holds: its current value when the script runs on the reference, else
    /// the value it starts with.
    Value(VariableValue),
    /// The engine cannot answer truthfully; the reason says why.
    Unknown(UnknownVariable),
    /// The reference carries no such script, or the script has no such variable.
    NotFound,
}

/// A variable's value as the host sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum VariableValue {
    None,
    Int(i32),
    Float(f32),
    Bool(bool),
    String(String),
    /// A form, by its key.
    Form(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownVariable {
    /// The script cannot be loaded or linked.
    NotLinkable,
    /// The script does not extend `ObjectReference`: the engine attaches it to references through
    /// what this version does not have (a `ReferenceAlias` of a quest, an `ActiveMagicEffect`).
    NotAttachedToReferences,
    /// The value the reference starts with names a quest alias, which this version does not have.
    AliasValue,
    /// The variable is a struct or an array (declared so, or a `Var` holding one), which has no
    /// host value.
    Composite,
    /// The value given to the variable does not fit its declared type (a form for an `Int`), and
    /// what the game makes of that is not known.
    TypeMismatch,
}

impl ScriptVm {
    /// The value of `variable` of the script `script` on the reference `form`, names compared
    /// case-insensitively as Papyrus does. A variable of a parent script counts; the backing
    /// variable of an auto property `P` is `::P_var`.
    ///
    /// With an instance of exactly `script` attached to `form`, its current value. Otherwise, when
    /// the reference carries the script (`attached` holds the property values the reference gives
    /// it, empty for none), the value an instance would start with: the property value of an auto
    /// property backed by the variable, else the variable's declared initial value. `attached` is
    /// `None` for a reference that does not carry the script. Of the property values:
    /// - one naming a quest alias answers `Unknown(AliasValue)`, as this version has no aliases;
    /// - an empty one gives the default of the variable's declared type;
    /// - one whose type is not the variable's declared type answers `Unknown(TypeMismatch)`: no
    ///   documented rule says what the game makes of it, so nothing is cast (a `Var` variable
    ///   holds any value as it is).
    ///
    /// Nothing is attached or run and no form is registered; only `script` itself (with its
    /// parents) is loaded and linked when it was not yet, since its variables are known only from
    /// its compiled file.
    pub fn script_variable(
        &mut self,
        form: &HostIdentity,
        attached: Option<&[PropertyInput]>,
        script: &str,
        variable: &str,
    ) -> ScriptVariable {
        let Ok(class) = self.machine.library.class(&Name::new(script)) else {
            return ScriptVariable::Unknown(UnknownVariable::NotLinkable);
        };
        if !class.extends(&Name::new(REFERENCE_TYPE)) {
            return ScriptVariable::Unknown(UnknownVariable::NotAttachedToReferences);
        }
        let variable = Name::new(variable);
        let Some(&slot) = class.members.get(&variable) else {
            return ScriptVariable::NotFound;
        };
        let declared = &class.variables[slot];
        if matches!(declared.ty, TypeRef::Array(_) | TypeRef::Struct(_)) {
            return ScriptVariable::Unknown(UnknownVariable::Composite);
        }
        if let Some(value) = self.live_value(form, &class.name, slot) {
            return self.host_value(&value, &declared.ty);
        }
        let Some(attached) = attached else {
            return ScriptVariable::NotFound;
        };
        match property_value(&class, slot, attached) {
            Some(input) => starting_value(&input.value, &declared.ty),
            None => self.host_value(&declared.initial, &declared.ty),
        }
    }

    /// The variable in `slot` of the instance of exactly `script` attached to `form`.
    fn live_value(&self, form: &HostIdentity, script: &Name, slot: usize) -> Option<Value> {
        let world = &self.machine.world;
        let handle = world.forms.find(form)?;
        world
            .forms
            .get(handle)
            .attached
            .iter()
            .filter_map(|&id| world.instances.get(id))
            .find(|instance| &instance.class.name == script)
            .map(|instance| instance.variables[slot].clone())
    }

    /// `value` as the host sees it, held by a variable declared `ty`.
    fn host_value(&self, value: &Value, ty: &TypeRef) -> ScriptVariable {
        let Value::Object(object) = value else {
            return not_an_object(value);
        };
        if !matches!(ty, TypeRef::Object(_) | TypeRef::Var) {
            return ScriptVariable::Unknown(UnknownVariable::TypeMismatch);
        }
        let form = self.machine.world.forms.get(object.form);
        ScriptVariable::Value(VariableValue::Form(form.identity.key.clone()))
    }
}

/// The value a variable declared `ty` starts with when the reference gives it `input`: the value
/// itself when its type is the declared one (or the variable is a `Var`), worked out without
/// registering the form or loading the declared type's script. A struct or array type was
/// answered before.
fn starting_value(input: &PropertyValue, ty: &TypeRef) -> ScriptVariable {
    let literal = match (input, ty) {
        (PropertyValue::Object { alias: Some(_), .. }, _) => {
            return ScriptVariable::Unknown(UnknownVariable::AliasValue);
        }
        (PropertyValue::Object { form, alias: None }, TypeRef::Object(_) | TypeRef::Var) => {
            return ScriptVariable::Value(VariableValue::Form(form.clone()));
        }
        (PropertyValue::None, _) => ty.default_value(),
        (PropertyValue::String(text), TypeRef::String | TypeRef::Var) => Value::string(text),
        (PropertyValue::Int(number), TypeRef::Int | TypeRef::Var) => Value::Int(*number),
        (PropertyValue::Float(number), TypeRef::Float | TypeRef::Var) => Value::Float(*number),
        (PropertyValue::Bool(flag), TypeRef::Bool | TypeRef::Var) => Value::Bool(*flag),
        _ => return ScriptVariable::Unknown(UnknownVariable::TypeMismatch),
    };
    not_an_object(&literal)
}

/// A value that is no form as the host sees it.
fn not_an_object(value: &Value) -> ScriptVariable {
    ScriptVariable::Value(match value {
        Value::None => VariableValue::None,
        Value::Int(int) => VariableValue::Int(*int),
        Value::Float(float) => VariableValue::Float(*float),
        Value::Bool(boolean) => VariableValue::Bool(*boolean),
        Value::Str(text) => VariableValue::String(text.to_string()),
        Value::Object(_) => return ScriptVariable::Unknown(UnknownVariable::TypeMismatch),
        Value::Struct(_) | Value::Array(_) => {
            return ScriptVariable::Unknown(UnknownVariable::Composite);
        }
    })
}

/// The attached value of the auto property whose variable is in `slot`, if the reference gives
/// one.
fn property_value<'a>(
    class: &Rc<ScriptClass>,
    slot: usize,
    attached: &'a [PropertyInput],
) -> Option<&'a PropertyInput> {
    attached.iter().find(|input| {
        class
            .property(&Name::new(&input.name))
            .is_some_and(|property| property.backing == Some(slot))
    })
}

#[cfg(test)]
mod tests;
