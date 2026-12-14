//! Runtime values: defaults, casts, comparisons, truthiness and string conversion.

use std::cell::{Ref, RefCell, RefMut};
use std::cmp::Ordering;
use std::fmt;
use std::rc::Rc;

use super::class::StructType;
use super::name::Name;
use super::object::{FormHandle, InstanceId};
use super::types::{StructName, TypeRef};

/// A Papyrus value. A slot declared `Var` holds the tagged value itself. `PartialEq` is exact
/// Rust equality (case-sensitive strings, identity of structs and arrays), not the Papyrus `==`.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    None,
    Int(i32),
    Float(f32),
    Bool(bool),
    Str(Rc<str>),
    Object(ObjectValue),
    Struct(StructRef),
    Array(ArrayRef),
}

/// A form, seen through one of its attached script instances when the value has a script type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectValue {
    pub(crate) form: FormHandle,
    pub(crate) instance: Option<InstanceId>,
}

impl ObjectValue {
    /// The form itself, not seen through any of its scripts.
    pub(crate) fn without_instance(self) -> Self {
        Self {
            instance: None,
            ..self
        }
    }
}

/// A struct with reference semantics: copies share the members.
#[derive(Clone)]
pub struct StructRef(Rc<RefCell<StructValue>>);

pub(crate) struct StructValue {
    pub ty: Rc<StructType>,
    pub members: Vec<Value>,
}

/// An array with reference semantics: copies share the elements.
#[derive(Clone)]
pub struct ArrayRef(Rc<RefCell<ArrayValue>>);

pub(crate) struct ArrayValue {
    pub element: TypeRef,
    pub items: Vec<Value>,
}

/// Names an object for string conversion.
pub(crate) trait DescribeObject {
    fn describe_object(&self, object: ObjectValue) -> String;
}

/// What casts need to know about objects beyond their values.
pub(crate) trait ObjectModel: DescribeObject {
    /// The object seen as `target`, or `None` when it is not one.
    fn cast_object(&mut self, object: ObjectValue, target: &Name) -> Option<ObjectValue>;
}

impl Value {
    pub fn string(text: &str) -> Value {
        Value::Str(Rc::from(text))
    }

    /// ASSUMED: arrays are true when they hold at least one element, as the cast documentation
    /// describes; every object, struct and non-empty string is true.
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::None => false,
            Value::Int(value) => *value != 0,
            Value::Float(value) => *value != 0.0,
            Value::Bool(value) => *value,
            Value::Str(text) => !text.is_empty(),
            Value::Object(_) | Value::Struct(_) => true,
            Value::Array(array) => !array.borrow().items.is_empty(),
        }
    }

    pub fn as_object(&self) -> Option<ObjectValue> {
        match self {
            Value::Object(object) => Some(*object),
            _ => None,
        }
    }
}

impl TypeRef {
    pub fn default_value(&self) -> Value {
        match self {
            TypeRef::Int => Value::Int(0),
            TypeRef::Float => Value::Float(0.0),
            TypeRef::Bool => Value::Bool(false),
            TypeRef::String => Value::string(""),
            TypeRef::None
            | TypeRef::Var
            | TypeRef::Object(_)
            | TypeRef::Struct(_)
            | TypeRef::Array(_) => Value::None,
        }
    }
}

impl StructRef {
    /// A new struct of `ty` holding the member defaults.
    pub(crate) fn new(ty: Rc<StructType>) -> Self {
        let members = ty
            .members
            .iter()
            .map(|member| member.default.clone())
            .collect();
        Self(Rc::new(RefCell::new(StructValue { ty, members })))
    }

    pub(crate) fn borrow(&self) -> Ref<'_, StructValue> {
        self.0.borrow()
    }

    pub(crate) fn borrow_mut(&self) -> RefMut<'_, StructValue> {
        self.0.borrow_mut()
    }

    pub(crate) fn type_name(&self) -> StructName {
        self.borrow().ty.name.clone()
    }

    pub(crate) fn member(&self, name: &Name) -> Option<Value> {
        let value = self.borrow();
        let index = value.ty.member_index(name)?;
        Some(value.members[index].clone())
    }
}

impl PartialEq for StructRef {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for StructRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Struct({}@{:p})", self.type_name(), Rc::as_ptr(&self.0))
    }
}

impl ArrayRef {
    pub(crate) fn new(element: TypeRef, items: Vec<Value>) -> Self {
        Self(Rc::new(RefCell::new(ArrayValue { element, items })))
    }

    pub(crate) fn borrow(&self) -> Ref<'_, ArrayValue> {
        self.0.borrow()
    }

    pub(crate) fn borrow_mut(&self) -> RefMut<'_, ArrayValue> {
        self.0.borrow_mut()
    }

    pub(crate) fn len(&self) -> usize {
        self.borrow().items.len()
    }
}

impl PartialEq for ArrayRef {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for ArrayRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let array = self.borrow();
        write!(
            f,
            "Array({}[{}]@{:p})",
            array.element,
            array.items.len(),
            Rc::as_ptr(&self.0)
        )
    }
}

/// The cast matrix, keyed by the target type and, where it matters, the source kind. A cast that
/// the compiler would reject yields the default of the target.
pub(crate) fn cast(value: &Value, target: &TypeRef, objects: &mut dyn ObjectModel) -> Value {
    match (value, target) {
        (_, TypeRef::Var) => value.clone(),
        (_, TypeRef::Bool) => Value::Bool(value.is_truthy()),
        (_, TypeRef::Int) => Value::Int(to_int(value)),
        (_, TypeRef::Float) => Value::Float(to_float(value)),
        (_, TypeRef::String) => Value::Str(display(value, objects).into()),
        (Value::Object(object), TypeRef::Object(name)) => objects
            .cast_object(*object, name)
            .map_or(Value::None, Value::Object),
        (Value::Struct(structure), TypeRef::Struct(name)) if &structure.type_name() == name => {
            value.clone()
        }
        (Value::Array(array), TypeRef::Array(element)) if array.borrow().element == **element => {
            value.clone()
        }
        (_, TypeRef::None | TypeRef::Object(_) | TypeRef::Struct(_) | TypeRef::Array(_)) => {
            Value::None
        }
    }
}

/// A literal (a stored default or an attached property value) as a value of its declared type:
/// scalars are cast, a string stays only in string and var slots, anything else is the default.
pub(crate) fn coerce_literal(literal: Value, ty: &TypeRef) -> Value {
    match (ty, &literal) {
        (TypeRef::Int, _) => Value::Int(to_int(&literal)),
        (TypeRef::Float, _) => Value::Float(to_float(&literal)),
        (TypeRef::Bool, _) => Value::Bool(literal.is_truthy()),
        (TypeRef::String, Value::Str(_)) | (TypeRef::Var, _) => literal,
        _ => ty.default_value(),
    }
}

/// The `is` opcode. ASSUMED: true when the value is not None and its runtime kind is the target
/// (no numeric widening); an object when it casts to the target; anything non-None is a `Var`.
pub(crate) fn is_type(value: &Value, target: &TypeRef, objects: &mut dyn ObjectModel) -> bool {
    match (value, target) {
        (Value::None, _) => false,
        (_, TypeRef::Var)
        | (Value::Int(_), TypeRef::Int)
        | (Value::Float(_), TypeRef::Float)
        | (Value::Bool(_), TypeRef::Bool)
        | (Value::Str(_), TypeRef::String) => true,
        (Value::Object(object), TypeRef::Object(name)) => {
            objects.cast_object(*object, name).is_some()
        }
        (Value::Struct(structure), TypeRef::Struct(name)) => &structure.type_name() == name,
        (Value::Array(array), TypeRef::Array(element)) => array.borrow().element == **element,
        _ => false,
    }
}

/// ASSUMED: floats truncate toward zero and saturate (NaN is 0); strings are read like C `atoi`
/// (leading whitespace, optional sign, decimal digits, 0 when there are none).
pub(crate) fn to_int(value: &Value) -> i32 {
    match value {
        Value::Int(value) => *value,
        Value::Float(value) => *value as i32,
        Value::Bool(value) => i32::from(*value),
        Value::Str(text) => parse_leading_int(text),
        Value::None | Value::Object(_) | Value::Struct(_) | Value::Array(_) => 0,
    }
}

/// ASSUMED: strings are read like C `atof` (the longest numeric prefix, 0 when there is none).
pub(crate) fn to_float(value: &Value) -> f32 {
    match value {
        Value::Int(value) => *value as f32,
        Value::Float(value) => *value,
        Value::Bool(value) => f32::from(u8::from(*value)),
        Value::Str(text) => parse_leading_float(text),
        Value::None | Value::Object(_) | Value::Struct(_) | Value::Array(_) => 0.0,
    }
}

/// The string conversion of every type.
///
/// ASSUMED: floats print with six decimals like C `%f` (`1.000000`); arrays print as
/// `[a, b]`; structs as `[Script#Struct <member=value, ...>]`.
pub(crate) fn display(value: &Value, objects: &dyn DescribeObject) -> String {
    display_nested(value, objects, 0)
}

/// Var members can make a struct or array contain itself, so nesting is cut off instead of
/// recursing forever.
const MAX_DISPLAY_NESTING: usize = 8;

fn display_nested(value: &Value, objects: &dyn DescribeObject, depth: usize) -> String {
    let nested = |item: &Value| display_nested(item, objects, depth + 1);
    match value {
        Value::None => "None".to_owned(),
        Value::Int(value) => value.to_string(),
        Value::Float(value) => format!("{value:.6}"),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Str(text) => text.to_string(),
        Value::Object(object) => objects.describe_object(*object),
        Value::Struct(_) | Value::Array(_) if depth >= MAX_DISPLAY_NESTING => "[...]".to_owned(),
        Value::Struct(structure) => {
            let structure = structure.borrow();
            let members: Vec<String> = structure
                .ty
                .members
                .iter()
                .zip(&structure.members)
                .map(|(member, value)| format!("{}={}", member.name, nested(value)))
                .collect();
            format!("[{} <{}>]", structure.ty.name, members.join(", "))
        }
        Value::Array(array) => {
            let items: Vec<String> = array.borrow().items.iter().map(nested).collect();
            format!("[{}]", items.join(", "))
        }
    }
}

/// The Papyrus `==`: strings ignore ASCII case, ints and floats compare numerically, objects by
/// form, structs and arrays by identity. Values of unrelated kinds are unequal.
#[allow(clippy::float_cmp, reason = "the Papyrus == compares numbers exactly")]
pub(crate) fn equals(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::None, Value::None) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Str(a), Value::Str(b)) => a.eq_ignore_ascii_case(b),
        (Value::Object(a), Value::Object(b)) => a.form == b.form,
        (Value::Struct(a), Value::Struct(b)) => a == b,
        (Value::Array(a), Value::Array(b)) => a == b,
        _ => numeric_pair(a, b).is_some_and(|(a, b)| a == b),
    }
}

/// The ordering of `<`, `<=`, `>`, `>=`: numbers numerically, strings ignoring ASCII case
/// (ASSUMED: byte-wise after folding). Other kinds are unordered, so every ordering test fails.
pub(crate) fn compare(a: &Value, b: &Value) -> Option<Ordering> {
    if let (Value::Str(a), Value::Str(b)) = (a, b) {
        let folded = |text: &str| {
            text.bytes()
                .map(|byte| byte.to_ascii_lowercase())
                .collect::<Vec<_>>()
        };
        return Some(folded(a).cmp(&folded(b)));
    }
    let (a, b) = numeric_pair(a, b)?;
    a.partial_cmp(&b)
}

fn numeric_pair(a: &Value, b: &Value) -> Option<(f64, f64)> {
    let number = |value: &Value| match value {
        Value::Int(value) => Some(f64::from(*value)),
        Value::Float(value) => Some(f64::from(*value)),
        _ => None,
    };
    Some((number(a)?, number(b)?))
}

fn parse_leading_int(text: &str) -> i32 {
    let text = text.trim_start();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let magnitude = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0_i64, |total, digit| {
            (total * 10 + i64::from(digit - b'0')).min(i64::from(i32::MAX) + 1)
        });
    let signed = if negative { -magnitude } else { magnitude };
    signed.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn parse_leading_float(text: &str) -> f32 {
    let text = text.trim_start();
    let bytes = text.as_bytes();
    let digits_from = |start: usize| {
        bytes[start.min(bytes.len())..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let integer_digits = digits_from(end);
    end += integer_digits;
    let mut fraction_digits = 0;
    if bytes.get(end) == Some(&b'.') {
        fraction_digits = digits_from(end + 1);
        end += 1 + fraction_digits;
    }
    if integer_digits + fraction_digits == 0 {
        return 0.0;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent_digits = digits_from(end + 1 + sign);
        if exponent_digits > 0 {
            end += 1 + sign + exponent_digits;
        }
    }
    text[..end].parse().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::papyrus::class::StructMemberDef;

    /// Objects 1 and 2 are distinct forms; form 1 has the script `Child` (extends `Parent`).
    struct Objects;

    fn object(form: u32) -> ObjectValue {
        ObjectValue {
            form: FormHandle::for_tests(form),
            instance: None,
        }
    }

    impl DescribeObject for Objects {
        fn describe_object(&self, object: ObjectValue) -> String {
            format!("[Form {:?}]", object.form)
        }
    }

    impl ObjectModel for Objects {
        fn cast_object(&mut self, object: ObjectValue, target: &Name) -> Option<ObjectValue> {
            let is_child = object.form == FormHandle::for_tests(1);
            let accepted = ["Child", "Parent"].map(Name::new).contains(target);
            (is_child && accepted).then_some(object)
        }
    }

    fn point_type() -> Rc<StructType> {
        Rc::new(StructType {
            name: StructName {
                script: Name::new("Owner"),
                name: Name::new("Point"),
            },
            members: vec![
                StructMemberDef {
                    name: Name::new("x"),
                    ty: TypeRef::Int,
                    default: Value::Int(1),
                },
                StructMemberDef {
                    name: Name::new("label"),
                    ty: TypeRef::String,
                    default: Value::string("a"),
                },
            ],
        })
    }

    fn point() -> Value {
        Value::Struct(StructRef::new(point_type()))
    }

    fn ints(items: &[i32]) -> Value {
        Value::Array(ArrayRef::new(
            TypeRef::Int,
            items.iter().copied().map(Value::Int).collect(),
        ))
    }

    fn cast_to(value: &Value, target: &TypeRef) -> Value {
        cast(value, target, &mut Objects)
    }

    fn obj_type(name: &str) -> TypeRef {
        TypeRef::Object(Name::new(name))
    }

    fn point_name() -> StructName {
        point_type().name.clone()
    }

    #[test]
    fn casts_to_bool_follow_truthiness() {
        let cases = [
            (Value::None, false),
            (Value::Int(0), false),
            (Value::Int(-3), true),
            (Value::Float(0.0), false),
            (Value::Float(0.25), true),
            (Value::Bool(true), true),
            (Value::string(""), false),
            (Value::string("False"), true),
            (Value::Object(object(2)), true),
            (point(), true),
            (ints(&[]), false),
            (ints(&[0]), true),
        ];
        for (value, expected) in cases {
            assert_eq!(
                cast_to(&value, &TypeRef::Bool),
                Value::Bool(expected),
                "{value:?}"
            );
        }
    }

    #[test]
    fn casts_to_int_truncate_parse_and_default() {
        let cases = [
            (Value::None, 0),
            (Value::Int(7), 7),
            (Value::Float(2.9), 2),
            (Value::Float(-2.9), -2),
            (Value::Float(f32::NAN), 0),
            (Value::Float(1e20), i32::MAX),
            (Value::Bool(true), 1),
            (Value::Bool(false), 0),
            (Value::string("42"), 42),
            (Value::string("  -17abc"), -17),
            (Value::string("+5"), 5),
            (Value::string("3.7"), 3),
            (Value::string("abc"), 0),
            (Value::string("99999999999"), i32::MAX),
            (Value::string("-99999999999"), i32::MIN),
            (Value::Object(object(2)), 0),
            (ints(&[1]), 0),
        ];
        for (value, expected) in cases {
            assert_eq!(
                cast_to(&value, &TypeRef::Int),
                Value::Int(expected),
                "{value:?}"
            );
        }
    }

    #[test]
    fn casts_to_float_widen_parse_and_default() {
        let cases = [
            (Value::None, 0.0),
            (Value::Int(-3), -3.0),
            (Value::Float(1.5), 1.5),
            (Value::Bool(true), 1.0),
            (Value::string("2.5"), 2.5),
            (Value::string(" -1.5e2x"), -150.0),
            (Value::string(".5"), 0.5),
            (Value::string("7e"), 7.0),
            (Value::string("e5"), 0.0),
            (Value::string("-"), 0.0),
            (point(), 0.0),
        ];
        for (value, expected) in cases {
            assert_eq!(
                cast_to(&value, &TypeRef::Float),
                Value::Float(expected),
                "{value:?}"
            );
        }
    }

    #[test]
    fn casts_to_string_print_every_kind() {
        let cases = [
            (Value::None, "None"),
            (Value::Int(-12), "-12"),
            (Value::Float(1.0), "1.000000"),
            (Value::Float(-0.125), "-0.125000"),
            (Value::Bool(true), "True"),
            (Value::Bool(false), "False"),
            (Value::string("Text"), "Text"),
            (Value::Object(object(2)), "[Form FormHandle(2)]"),
            (point(), "[Owner#Point <x=1, label=a>]"),
            (ints(&[1, 2]), "[1, 2]"),
            (ints(&[]), "[]"),
        ];
        for (value, expected) in cases {
            assert_eq!(
                cast_to(&value, &TypeRef::String),
                Value::string(expected),
                "{value:?}"
            );
        }
    }

    #[test]
    fn casts_to_var_keep_the_value() {
        let array = ints(&[1]);
        for value in [Value::None, Value::Int(3), Value::string("s"), array] {
            assert_eq!(cast_to(&value, &TypeRef::Var), value);
        }
    }

    #[test]
    fn object_casts_ask_the_object_model() {
        let child = Value::Object(object(1));
        assert_eq!(cast_to(&child, &obj_type("Parent")), child);
        assert_eq!(cast_to(&child, &obj_type("Unrelated")), Value::None);
        assert_eq!(
            cast_to(&Value::Object(object(2)), &obj_type("Parent")),
            Value::None
        );
    }

    #[test]
    fn non_objects_cast_to_object_types_as_none() {
        for value in [Value::None, Value::Int(1), Value::string("x"), point()] {
            assert_eq!(cast_to(&value, &obj_type("Form")), Value::None);
        }
    }

    #[test]
    fn struct_casts_keep_the_same_type_only() {
        let value = point();
        let other = StructName {
            script: Name::new("Owner"),
            name: Name::new("Other"),
        };
        assert_eq!(cast_to(&value, &TypeRef::Struct(point_name())), value);
        assert_eq!(cast_to(&value, &TypeRef::Struct(other)), Value::None);
        assert_eq!(
            cast_to(&Value::Int(1), &TypeRef::Struct(point_name())),
            Value::None
        );
    }

    #[test]
    fn array_casts_keep_the_same_element_type_only() {
        let value = ints(&[1]);
        assert_eq!(
            cast_to(&value, &TypeRef::Array(Box::new(TypeRef::Int))),
            value
        );
        assert_eq!(
            cast_to(&value, &TypeRef::Array(Box::new(TypeRef::Float))),
            Value::None
        );
        assert_eq!(
            cast_to(&Value::Int(1), &TypeRef::Array(Box::new(TypeRef::Int))),
            Value::None
        );
    }

    #[test]
    fn casts_to_none_yield_none() {
        assert_eq!(cast_to(&Value::Int(5), &TypeRef::None), Value::None);
    }

    #[test]
    fn defaults_follow_the_declared_type() {
        let cases = [
            (TypeRef::Int, Value::Int(0)),
            (TypeRef::Float, Value::Float(0.0)),
            (TypeRef::Bool, Value::Bool(false)),
            (TypeRef::String, Value::string("")),
            (TypeRef::Var, Value::None),
            (obj_type("Actor"), Value::None),
            (TypeRef::Struct(point_name()), Value::None),
            (TypeRef::Array(Box::new(TypeRef::Int)), Value::None),
        ];
        for (ty, expected) in cases {
            assert_eq!(ty.default_value(), expected, "{ty}");
        }
    }

    #[test]
    fn equality_follows_papyrus_rules() {
        let shared = ints(&[1]);
        let a_point = point();
        let cases = [
            (Value::None, Value::None, true),
            (Value::Int(2), Value::Int(2), true),
            (Value::Int(2), Value::Float(2.0), true),
            (Value::Float(2.5), Value::Int(2), false),
            (Value::string("Hello"), Value::string("hELLO"), true),
            (Value::string("Hello"), Value::string("Hell"), false),
            (Value::Bool(true), Value::Bool(true), true),
            (Value::Bool(true), Value::Int(1), false),
            (Value::Object(object(1)), Value::Object(object(1)), true),
            (Value::Object(object(1)), Value::Object(object(2)), false),
            (Value::Object(object(1)), Value::None, false),
            (shared.clone(), shared, true),
            (ints(&[1]), ints(&[1]), false),
            (a_point.clone(), a_point, true),
            (point(), point(), false),
        ];
        for (a, b, expected) in cases {
            assert_eq!(equals(&a, &b), expected, "{a:?} == {b:?}");
        }
    }

    #[test]
    fn instances_of_one_form_are_the_same_object() {
        let through_script = ObjectValue {
            instance: Some(InstanceId::for_tests(4)),
            ..object(1)
        };
        assert!(equals(
            &Value::Object(through_script),
            &Value::Object(object(1))
        ));
    }

    #[test]
    fn ordering_compares_numbers_and_strings() {
        let cases = [
            (Value::Int(1), Value::Int(2), Some(Ordering::Less)),
            (Value::Int(3), Value::Float(2.5), Some(Ordering::Greater)),
            (
                Value::string("apple"),
                Value::string("BANANA"),
                Some(Ordering::Less),
            ),
            (
                Value::string("ABC"),
                Value::string("abc"),
                Some(Ordering::Equal),
            ),
            (Value::Float(f32::NAN), Value::Float(1.0), None),
            (Value::Bool(false), Value::Bool(true), None),
            (Value::None, Value::Int(0), None),
        ];
        for (a, b, expected) in cases {
            assert_eq!(compare(&a, &b), expected, "{a:?} <=> {b:?}");
        }
    }

    #[test]
    fn is_checks_the_runtime_kind() {
        let cases = [
            (Value::Int(1), TypeRef::Int, true),
            (Value::Int(1), TypeRef::Float, false),
            (Value::Float(1.0), TypeRef::Float, true),
            (Value::Bool(false), TypeRef::Bool, true),
            (Value::string(""), TypeRef::String, true),
            (Value::None, TypeRef::Var, false),
            (Value::None, obj_type("Form"), false),
            (Value::Int(1), TypeRef::Var, true),
            (Value::Object(object(1)), obj_type("Child"), true),
            (Value::Object(object(2)), obj_type("Child"), false),
            (point(), TypeRef::Struct(point_name()), true),
            (point(), TypeRef::Int, false),
            (ints(&[]), TypeRef::Array(Box::new(TypeRef::Int)), true),
            (ints(&[]), TypeRef::Array(Box::new(TypeRef::Bool)), false),
        ];
        for (value, ty, expected) in cases {
            assert_eq!(
                is_type(&value, &ty, &mut Objects),
                expected,
                "{value:?} is {ty}"
            );
        }
    }

    #[test]
    fn a_struct_that_contains_itself_prints_without_recursing_forever() {
        let structure = StructRef::new(point_type());
        structure.borrow_mut().members[1] = Value::Struct(structure.clone());
        let text = display(&Value::Struct(structure), &Objects);
        assert!(text.ends_with("[...]>]>]>]>]>]>]>]>]"), "{text}");
    }

    #[test]
    fn struct_copies_share_members() {
        let original = StructRef::new(point_type());
        let copy = original.clone();
        copy.borrow_mut().members[0] = Value::Int(9);
        assert_eq!(original.member(&Name::new("X")), Some(Value::Int(9)));
        assert_eq!(original.member(&Name::new("missing")), None);
    }
}
