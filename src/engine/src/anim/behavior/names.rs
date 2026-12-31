//! Graph-independent event, variable and character property ids. Behavior graphs link to each other
//! by name, so every graph's local indices map onto these global tables.

use std::collections::HashMap;

use glam::{Quat, Vec4};

use super::format::VariableType;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VariableId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PropertyId(pub u32);

/// Index into the compiled behavior's bone weight masks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MaskId(pub u32);

/// What a variable bound to a node field reads from or writes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueSlot {
    Variable(VariableId),
    Property(PropertyId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerTarget {
    BoneWeights(MaskId),
    /// A target the interpreter does not use yet (bone index arrays, other objects).
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Real(f32),
    Vector(Vec4),
    Quaternion(Quat),
    Pointer(Option<PointerTarget>),
}

impl Value {
    pub fn default_for(ty: VariableType) -> Self {
        match ty {
            VariableType::Bool => Self::Bool(false),
            VariableType::Int8 | VariableType::Int16 | VariableType::Int32 => Self::Int(0),
            VariableType::Real => Self::Real(0.0),
            VariableType::Pointer => Self::Pointer(None),
            VariableType::Vector3 | VariableType::Vector4 => Self::Vector(Vec4::ZERO),
            VariableType::Quaternion => Self::Quaternion(Quat::IDENTITY),
        }
    }

    /// False for a NaN or infinite real, vector or quaternion component.
    pub fn is_finite(&self) -> bool {
        match *self {
            Self::Real(value) => value.is_finite(),
            Self::Vector(value) => value.is_finite(),
            Self::Quaternion(value) => value.is_finite(),
            Self::Bool(_) | Self::Int(_) | Self::Pointer(_) => true,
        }
    }

    /// Numeric view of a scalar value; `None` for vectors, quaternions and pointers.
    pub fn as_scalar(&self) -> Option<f32> {
        match *self {
            Self::Bool(value) => Some(if value { 1.0 } else { 0.0 }),
            Self::Int(value) => Some(value as f32),
            Self::Real(value) => Some(value),
            Self::Vector(_) | Self::Quaternion(_) | Self::Pointer(_) => None,
        }
    }

    fn kind_matches(&self, ty: VariableType) -> bool {
        matches!(
            (self, ty),
            (Self::Bool(_), VariableType::Bool)
                | (
                    Self::Int(_),
                    VariableType::Int8 | VariableType::Int16 | VariableType::Int32
                )
                | (Self::Real(_), VariableType::Real)
                | (Self::Pointer(_), VariableType::Pointer)
                | (
                    Self::Vector(_),
                    VariableType::Vector3 | VariableType::Vector4
                )
                | (Self::Quaternion(_), VariableType::Quaternion)
        )
    }
}

fn clamp_int(ty: VariableType, value: i32) -> i32 {
    match ty {
        VariableType::Int8 => value.clamp(i32::from(i8::MIN), i32::from(i8::MAX)),
        VariableType::Int16 => value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)),
        _ => value,
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum VariableError {
    #[error("variable {id:?} is {ty:?} and cannot hold {value:?}")]
    TypeMismatch {
        id: VariableId,
        ty: VariableType,
        value: Value,
    },
    #[error("variable {id:?} cannot hold the non-finite value {value:?}")]
    NonFinite { id: VariableId, value: Value },
}

#[derive(Clone, Debug, Default)]
struct Interner {
    names: Vec<String>,
    by_name: HashMap<String, u32>,
}

impl Interner {
    /// The id of `name`, and whether it was new.
    fn intern(&mut self, name: &str) -> (u32, bool) {
        if let Some(&id) = self.by_name.get(name) {
            return (id, false);
        }
        let id = self.names.len() as u32;
        self.names.push(name.to_owned());
        self.by_name.insert(name.to_owned(), id);
        (id, true)
    }

    fn get(&self, name: &str) -> Option<u32> {
        self.by_name.get(name).copied()
    }

    fn name(&self, id: u32) -> &str {
        &self.names[id as usize]
    }

    fn len(&self) -> usize {
        self.names.len()
    }
}

/// Names and types of one id space (graph variables or character properties).
#[derive(Clone, Debug, Default)]
struct TypedNames {
    names: Interner,
    types: Vec<VariableType>,
}

/// Global event, variable and character property names. Variables and properties are separate id
/// spaces, as in Havok.
#[derive(Clone, Debug, Default)]
pub struct NameTable {
    events: Interner,
    variables: TypedNames,
    properties: TypedNames,
}

impl NameTable {
    pub fn event_id(&self, name: &str) -> Option<EventId> {
        self.events.get(name).map(EventId)
    }

    pub fn event_name(&self, id: EventId) -> &str {
        self.events.name(id.0)
    }

    /// The event whose name equals `name` without regard to ASCII case.
    pub fn event_ignoring_case(&self, name: &str) -> Option<EventId> {
        self.events
            .names
            .iter()
            .position(|event| event.eq_ignore_ascii_case(name))
            .map(|index| EventId(index as u32))
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn variable_id(&self, name: &str) -> Option<VariableId> {
        self.variables.names.get(name).map(VariableId)
    }

    pub fn variable_name(&self, id: VariableId) -> &str {
        self.variables.names.name(id.0)
    }

    /// Every variable with its name, in id order.
    pub fn variables(&self) -> impl Iterator<Item = (VariableId, &str)> {
        self.variables
            .names
            .names
            .iter()
            .enumerate()
            .map(|(index, name)| (VariableId(index as u32), name.as_str()))
    }

    pub fn variable_type(&self, id: VariableId) -> VariableType {
        self.variables.types[id.0 as usize]
    }

    pub fn property_id(&self, name: &str) -> Option<PropertyId> {
        self.properties.names.get(name).map(PropertyId)
    }

    pub fn property_name(&self, id: PropertyId) -> &str {
        self.properties.names.name(id.0)
    }

    pub fn slot_type(&self, slot: ValueSlot) -> VariableType {
        match slot {
            ValueSlot::Variable(id) => self.variables.types[id.0 as usize],
            ValueSlot::Property(id) => self.properties.types[id.0 as usize],
        }
    }
}

/// Builds the name table and the initial values together; the first declaration of a name wins.
#[derive(Clone, Debug, Default)]
pub(super) struct NameTableBuilder {
    names: NameTable,
    variables: Vec<Value>,
    properties: Vec<Value>,
}

/// A redeclaration of a name with another type than the first declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TypeConflict {
    pub declared: VariableType,
}

impl NameTableBuilder {
    pub fn intern_event(&mut self, name: &str) -> EventId {
        EventId(self.names.events.intern(name).0)
    }

    pub fn declare_variable(
        &mut self,
        name: &str,
        ty: VariableType,
        initial: Value,
    ) -> (VariableId, Option<TypeConflict>) {
        let (id, conflict) = declare(
            &mut self.names.variables,
            &mut self.variables,
            name,
            ty,
            initial,
        );
        (VariableId(id), conflict)
    }

    pub fn declare_property(
        &mut self,
        name: &str,
        ty: VariableType,
        initial: Value,
    ) -> (PropertyId, Option<TypeConflict>) {
        let (id, conflict) = declare(
            &mut self.names.properties,
            &mut self.properties,
            name,
            ty,
            initial,
        );
        (PropertyId(id), conflict)
    }

    pub fn names(&self) -> &NameTable {
        &self.names
    }

    /// Continues from names already handed out and the current values, so new declarations append.
    pub fn resume(names: NameTable, values: &VariableStore) -> Self {
        Self {
            names,
            variables: values.variables.clone(),
            properties: values.properties.clone(),
        }
    }

    pub fn finish(self) -> (NameTable, VariableStore) {
        let store = VariableStore {
            variable_types: self.names.variables.types.clone(),
            property_types: self.names.properties.types.clone(),
            variables: self.variables,
            properties: self.properties,
        };
        (self.names, store)
    }
}

fn declare(
    names: &mut TypedNames,
    values: &mut Vec<Value>,
    name: &str,
    ty: VariableType,
    initial: Value,
) -> (u32, Option<TypeConflict>) {
    let (id, new) = names.names.intern(name);
    if new {
        names.types.push(ty);
        values.push(initial);
        return (id, None);
    }
    let declared = names.types[id as usize];
    (id, (declared != ty).then_some(TypeConflict { declared }))
}

/// Current variable and character property values of one behavior instance.
#[derive(Clone, Debug)]
pub struct VariableStore {
    variable_types: Vec<VariableType>,
    property_types: Vec<VariableType>,
    variables: Vec<Value>,
    properties: Vec<Value>,
}

impl VariableStore {
    pub fn get(&self, slot: ValueSlot) -> Value {
        match slot {
            ValueSlot::Variable(id) => self.variables[id.0 as usize],
            ValueSlot::Property(id) => self.properties[id.0 as usize],
        }
    }

    pub fn variable(&self, id: VariableId) -> Value {
        self.variables[id.0 as usize]
    }

    pub fn variable_count(&self) -> usize {
        self.variables.len()
    }

    /// The variable's value, `None` for an id this store has no slot for.
    pub fn get_variable(&self, id: VariableId) -> Option<Value> {
        self.variables.get(id.0 as usize).copied()
    }

    /// Whether `value` is of the variable's own kind, as [`Self::set_variable`] requires.
    pub fn check_variable(&self, id: VariableId, value: Value) -> Result<(), VariableError> {
        let ty = self.variable_types[id.0 as usize];
        if !value.kind_matches(ty) {
            Err(VariableError::TypeMismatch { id, ty, value })
        } else if !value.is_finite() {
            Err(VariableError::NonFinite { id, value })
        } else {
            Ok(())
        }
    }

    /// Writes a value of the variable's own kind; integers are clamped to the variable's width.
    pub fn set_variable(&mut self, id: VariableId, value: Value) -> Result<(), VariableError> {
        self.check_variable(id, value)?;
        let ty = self.variable_types[id.0 as usize];
        self.variables[id.0 as usize] = match value {
            Value::Int(int) => Value::Int(clamp_int(ty, int)),
            other => other,
        };
        Ok(())
    }

    fn slot_mut(&mut self, slot: ValueSlot) -> (VariableType, &mut Value) {
        match slot {
            ValueSlot::Variable(id) => (
                self.variable_types[id.0 as usize],
                &mut self.variables[id.0 as usize],
            ),
            ValueSlot::Property(id) => (
                self.property_types[id.0 as usize],
                &mut self.properties[id.0 as usize],
            ),
        }
    }

    /// Stores a numeric node output in a scalar slot, converting the way a C cast would. A refused
    /// value leaves the slot unchanged.
    pub(super) fn set_scalar(&mut self, slot: ValueSlot, value: f32) -> Result<(), StoreRefused> {
        if !value.is_finite() {
            return Err(StoreRefused::NonFinite);
        }
        let (ty, stored) = self.slot_mut(slot);
        *stored = match ty {
            VariableType::Bool => Value::Bool(value != 0.0),
            VariableType::Int8 | VariableType::Int16 | VariableType::Int32 => {
                Value::Int(clamp_int(ty, value as i32))
            }
            VariableType::Real => Value::Real(value),
            VariableType::Pointer
            | VariableType::Vector3
            | VariableType::Vector4
            | VariableType::Quaternion => return Err(StoreRefused::NotScalar),
        };
        Ok(())
    }
}

/// Why a node output was not stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StoreRefused {
    NonFinite,
    /// The slot holds a vector, quaternion or pointer; compiling reported such a binding.
    NotScalar,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redeclaring_a_name_keeps_the_first_id_type_and_value() {
        let mut builder = NameTableBuilder::default();
        let (first, _) = builder.declare_variable("Speed", VariableType::Real, Value::Real(2.0));
        let (second, conflict) =
            builder.declare_variable("Speed", VariableType::Int32, Value::Int(5));
        assert_eq!(first, second);
        assert_eq!(
            conflict,
            Some(TypeConflict {
                declared: VariableType::Real
            })
        );
        let (_, store) = builder.finish();
        assert_eq!(store.variable(first), Value::Real(2.0));
    }

    #[test]
    fn set_variable_rejects_another_kind_and_clamps_narrow_integers() {
        let mut builder = NameTableBuilder::default();
        let (small, _) = builder.declare_variable("Small", VariableType::Int8, Value::Int(0));
        let (_, mut store) = builder.finish();
        store.set_variable(small, Value::Int(1000)).unwrap();
        assert_eq!(store.variable(small), Value::Int(127));
        assert!(matches!(
            store.set_variable(small, Value::Real(1.0)),
            Err(VariableError::TypeMismatch { .. })
        ));
    }

    #[test]
    fn set_scalar_converts_to_the_slot_type() {
        let mut builder = NameTableBuilder::default();
        let (flag, _) = builder.declare_variable("Flag", VariableType::Bool, Value::Bool(false));
        let (count, _) = builder.declare_variable("Count", VariableType::Int32, Value::Int(0));
        let (dir, _) =
            builder.declare_variable("Dir", VariableType::Vector4, Value::Vector(Vec4::ZERO));
        let (_, mut store) = builder.finish();
        assert_eq!(store.set_scalar(ValueSlot::Variable(flag), 0.5), Ok(()));
        assert_eq!(store.set_scalar(ValueSlot::Variable(count), -2.7), Ok(()));
        assert_eq!(
            store.set_scalar(ValueSlot::Variable(dir), 1.0),
            Err(StoreRefused::NotScalar)
        );
        assert_eq!(
            store.set_scalar(ValueSlot::Variable(count), f32::NAN),
            Err(StoreRefused::NonFinite)
        );
        assert_eq!(store.variable(count), Value::Int(-2));
        assert_eq!(store.variable(flag), Value::Bool(true));
    }
}
