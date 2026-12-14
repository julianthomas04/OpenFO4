//! Declares a graph's events, variables and character properties in the global tables and parses
//! their initial values.

use glam::{Quat, Vec4};
use serde_json::Value as JsonValue;

use super::super::format::{CharacterFile, RawVariable, VariableType};
use super::super::names::{PointerTarget, Value, ValueSlot};
use super::super::report::Issue;
use super::scope::GraphScope;
use super::{CharacterArray, Compiler};

/// An initial value the JSON cannot hold for the declared type.
struct BadInitial;

fn four_floats(json: &JsonValue) -> Result<[f32; 4], BadInitial> {
    let items = json
        .as_array()
        .filter(|items| items.len() == 4)
        .ok_or(BadInitial)?;
    let mut out = [0.0; 4];
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = item.as_f64().ok_or(BadInitial)? as f32;
    }
    Ok(out)
}

/// Parses every type but pointers, whose targets depend on the file kind.
fn scalar_or_vector_initial(ty: VariableType, json: &JsonValue) -> Result<Value, BadInitial> {
    if json.is_null() {
        return Ok(Value::default_for(ty));
    }
    match ty {
        VariableType::Bool => json.as_bool().map(Value::Bool).ok_or(BadInitial),
        VariableType::Int8 | VariableType::Int16 | VariableType::Int32 => json
            .as_i64()
            .and_then(|int| i32::try_from(int).ok())
            .map(Value::Int)
            .ok_or(BadInitial),
        VariableType::Real => json
            .as_f64()
            .map(|real| Value::Real(real as f32))
            .ok_or(BadInitial),
        VariableType::Vector3 | VariableType::Vector4 => {
            four_floats(json).map(|xyzw| Value::Vector(Vec4::from_array(xyzw)))
        }
        VariableType::Quaternion => {
            four_floats(json).map(|xyzw| Value::Quaternion(Quat::from_array(xyzw).normalize()))
        }
        VariableType::Pointer => Err(BadInitial),
    }
}

/// The id a non-null pointer initial value holds; `Ok(None)` for null.
fn pointer_id(json: &JsonValue) -> Result<Option<i32>, BadInitial> {
    if json.is_null() {
        return Ok(None);
    }
    json.as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .map(Some)
        .ok_or(BadInitial)
}

/// A behavior pointer variable names a node of its file; only bone weight arrays are usable targets.
fn graph_pointer_initial(
    scope: &GraphScope<'_>,
    variable: &RawVariable,
) -> Result<Value, BadInitial> {
    let Some(local) = pointer_id(&variable.initial)? else {
        return Ok(Value::Pointer(None));
    };
    let target = match scope.masks.get(&local) {
        Some(mask) => PointerTarget::BoneWeights(*mask),
        None if usize::try_from(local).is_ok_and(|index| index < scope.file.nodes.len()) => {
            PointerTarget::Other
        }
        None => return Err(BadInitial),
    };
    Ok(Value::Pointer(Some(target)))
}

fn bad_initial(variable: &RawVariable) -> Issue {
    Issue::BadInitialValue {
        name: variable.name.clone(),
        value: variable.initial.to_string(),
    }
}

impl Compiler<'_> {
    pub(super) fn character_initial(
        &mut self,
        character: &CharacterFile,
        variable: &RawVariable,
    ) -> Value {
        let parsed = if variable.ty == VariableType::Pointer {
            pointer_id(&variable.initial).and_then(|id| match id {
                None => Ok(Value::Pointer(None)),
                Some(id) => match self.character_arrays.get(&id) {
                    Some(CharacterArray::BoneWeights(mask)) => {
                        Ok(Value::Pointer(Some(PointerTarget::BoneWeights(*mask))))
                    }
                    Some(CharacterArray::BoneIndices) => {
                        Ok(Value::Pointer(Some(PointerTarget::Other)))
                    }
                    None => Err(BadInitial),
                },
            })
        } else {
            scalar_or_vector_initial(variable.ty, &variable.initial)
        };
        parsed.unwrap_or_else(|BadInitial| {
            self.report
                .push(&character.file, None, bad_initial(variable));
            Value::default_for(variable.ty)
        })
    }

    /// Interns the file's events and declares its variables and character properties. Needs the
    /// file's bone weight masks, which pointer variables may name.
    pub(super) fn declare_graph_names(&mut self, scope: &mut GraphScope<'_>) {
        let file = scope.file;
        scope.events = file
            .events
            .iter()
            .map(|name| self.names.intern_event(name))
            .collect();

        for variable in &file.variables {
            let initial = if variable.ty == VariableType::Pointer {
                graph_pointer_initial(scope, variable)
            } else {
                scalar_or_vector_initial(variable.ty, &variable.initial)
            };
            let initial = initial.unwrap_or_else(|BadInitial| {
                self.report.push(&file.file, None, bad_initial(variable));
                Value::default_for(variable.ty)
            });
            let (id, conflict) = self
                .names
                .declare_variable(&variable.name, variable.ty, initial);
            if let Some(conflict) = conflict {
                self.report.push(
                    &file.file,
                    None,
                    Issue::TypeConflict {
                        kind: "variable",
                        name: variable.name.clone(),
                        declared: conflict.declared,
                        ty: variable.ty,
                    },
                );
            }
            self.declared_variables.push(id);
            scope
                .variables
                .push((id, conflict.map_or(variable.ty, |c| c.declared)));
        }

        for property in &file.character_properties {
            let resolved = self
                .names
                .names()
                .property_id(&property.name)
                .map(|id| (id, self.names.names().slot_type(ValueSlot::Property(id))));
            match resolved {
                None => self.report.push(
                    &file.file,
                    None,
                    Issue::UnknownProperty {
                        name: property.name.clone(),
                    },
                ),
                Some((_, declared)) if declared != property.ty => self.report.push(
                    &file.file,
                    None,
                    Issue::TypeConflict {
                        kind: "character property",
                        name: property.name.clone(),
                        declared,
                        ty: property.ty,
                    },
                ),
                Some(_) => {}
            }
            scope.properties.push(resolved);
        }
    }
}
