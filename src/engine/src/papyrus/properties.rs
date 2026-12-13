//! Property values from the attachment data of a form, turned into script values when an
//! instance is created.
//!
//! The installer writes the values as JSON: a list of `{"name", "flags", "type", "value"}`
//! entries. `type` is `object`, `string`, `int`, `float`, `bool`, `var` or `struct`, with `[]`
//! appended for arrays. Values by type: an object is `{"form": "<form key>", "alias": <id>}`, a
//! var is `{"type", "value"}` of what it holds, a struct is a list of entries of its members,
//! an array is a list of element values; `null` is None. Only [`parse_properties`] knows this
//! shape, so a change of the installer format is contained here.

use serde_json::Value as Json;

use super::library::Library;
use super::name::Name;
use super::object::FormTable;
use super::types::TypeRef;
use super::value::{self, ArrayRef, ObjectValue, StructRef, Value};

const ARRAY_SUFFIX: &str = "[]";

#[derive(Debug, Clone, PartialEq)]
pub struct PropertyInput {
    pub name: String,
    pub value: PropertyValue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    None,
    /// A form by key. The alias id is kept but not used: the machine has no quest aliases yet.
    Object {
        form: String,
        alias: Option<i32>,
    },
    String(String),
    Int(i32),
    Float(f32),
    Bool(bool),
    Struct(Vec<PropertyInput>),
    Array(Vec<PropertyValue>),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PropertyError {
    #[error("the property data is not valid JSON: {0}")]
    Json(String),
    #[error("{path}: {problem}")]
    Shape { path: String, problem: String },
}

/// Parses the property list of one script attachment.
pub fn parse_properties(json: &str) -> Result<Vec<PropertyInput>, PropertyError> {
    let document: Json =
        serde_json::from_str(json).map_err(|error| PropertyError::Json(error.to_string()))?;
    entries(&document, "properties")
}

fn entries(json: &Json, path: &str) -> Result<Vec<PropertyInput>, PropertyError> {
    let list = json
        .as_array()
        .ok_or_else(|| shape(path, "expected a list"))?;
    list.iter()
        .enumerate()
        .map(|(index, entry)| {
            let path = format!("{path}[{index}]");
            let name = text_field(entry, "name", &path)?;
            let path = format!("{path} ({name})");
            let ty = text_field(entry, "type", &path)?;
            let value = typed_value(&ty, entry.get("value").unwrap_or(&Json::Null), &path)?;
            Ok(PropertyInput { name, value })
        })
        .collect()
}

fn typed_value(ty: &str, json: &Json, path: &str) -> Result<PropertyValue, PropertyError> {
    if json.is_null() {
        return Ok(PropertyValue::None);
    }
    if let Some(element) = ty.strip_suffix(ARRAY_SUFFIX) {
        let items = json
            .as_array()
            .ok_or_else(|| shape(path, "expected a list"))?;
        return items
            .iter()
            .enumerate()
            .map(|(index, item)| typed_value(element, item, &format!("{path}[{index}]")))
            .collect::<Result<_, _>>()
            .map(PropertyValue::Array);
    }
    let mismatch = || shape(path, &format!("the value does not fit the type {ty}"));
    match ty.to_ascii_lowercase().as_str() {
        "object" => Ok(PropertyValue::Object {
            form: text_field(json, "form", path)?,
            alias: match json.get("alias") {
                None | Some(Json::Null) => None,
                Some(alias) => Some(
                    alias
                        .as_i64()
                        .and_then(|id| i32::try_from(id).ok())
                        .ok_or_else(|| shape(path, "the alias is not an integer"))?,
                ),
            },
        }),
        "string" => json
            .as_str()
            .map(|text| PropertyValue::String(text.to_owned()))
            .ok_or_else(mismatch),
        "int" => json
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .map(PropertyValue::Int)
            .ok_or_else(mismatch),
        "float" => json
            .as_f64()
            .map(|number| PropertyValue::Float(number as f32))
            .ok_or_else(mismatch),
        "bool" => json.as_bool().map(PropertyValue::Bool).ok_or_else(mismatch),
        "var" => {
            let inner = text_field(json, "type", path)?;
            typed_value(&inner, json.get("value").unwrap_or(&Json::Null), path)
        }
        "struct" => entries(json, path).map(PropertyValue::Struct),
        _ => Err(shape(path, &format!("unknown type {ty}"))),
    }
}

fn text_field(json: &Json, field: &str, path: &str) -> Result<String, PropertyError> {
    json.get(field)
        .and_then(Json::as_str)
        .map(str::to_owned)
        .ok_or_else(|| shape(path, &format!("the field {field} is missing or not text")))
}

fn shape(path: &str, problem: &str) -> PropertyError {
    PropertyError::Shape {
        path: path.to_owned(),
        problem: problem.to_owned(),
    }
}

/// A property value as a script value of the declared type. Objects become forms looked up by
/// key (an unknown key gets a form the host has not reported); scalars are cast to the type.
pub(crate) fn to_value(
    input: &PropertyValue,
    ty: &TypeRef,
    library: &mut Library,
    forms: &mut FormTable,
) -> Value {
    let scalar = |literal: Value| value::coerce_literal(literal, ty);
    match (input, ty) {
        (PropertyValue::None, _) => ty.default_value(),
        (PropertyValue::Object { form, .. }, _) => Value::Object(ObjectValue {
            form: forms.by_key(form),
            instance: None,
        }),
        (PropertyValue::String(text), _) => scalar(Value::string(text)),
        (PropertyValue::Int(number), _) => scalar(Value::Int(*number)),
        (PropertyValue::Float(number), _) => scalar(Value::Float(*number)),
        (PropertyValue::Bool(flag), _) => scalar(Value::Bool(*flag)),
        (PropertyValue::Struct(members), TypeRef::Struct(name)) => {
            let Some(struct_type) = library.struct_type(name) else {
                tracing::warn!("papyrus: the struct type {name} of a property does not exist");
                return Value::None;
            };
            let structure = StructRef::new(struct_type);
            for member in members {
                let member_name = Name::new(&member.name);
                let Some(index) = structure.borrow().ty.member_index(&member_name) else {
                    tracing::warn!("papyrus: the struct {name} has no member {member_name}");
                    continue;
                };
                let member_type = structure.borrow().ty.members[index].ty.clone();
                let member_value = to_value(&member.value, &member_type, library, forms);
                structure.borrow_mut().members[index] = member_value;
            }
            Value::Struct(structure)
        }
        (PropertyValue::Array(items), TypeRef::Array(element)) => {
            let items = items
                .iter()
                .map(|item| to_value(item, element, library, forms))
                .collect();
            Value::Array(ArrayRef::new((**element).clone(), items))
        }
        (PropertyValue::Struct(_) | PropertyValue::Array(_), _) => {
            tracing::warn!("papyrus: a property value does not fit the declared type {ty}");
            ty.default_value()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Vec<PropertyInput> {
        parse_properties(json).unwrap_or_else(|error| panic!("{error}"))
    }

    fn input(name: &str, value: PropertyValue) -> PropertyInput {
        PropertyInput {
            name: name.to_owned(),
            value,
        }
    }

    #[test]
    fn every_type_parses() {
        let parsed = parse(
            r#"[
                {"name": "Anim", "flags": 1, "type": "string", "value": "stage2"},
                {"name": "Count", "type": "int", "value": -3},
                {"name": "Speed", "type": "float", "value": 1.5},
                {"name": "On", "type": "bool", "value": true},
                {"name": "Ref", "type": "object", "value": {"form": "075039:Fallout4.esm", "alias": 2}},
                {"name": "Plain", "type": "object", "value": {"form": "000014:Fallout4.esm"}},
                {"name": "Held", "type": "var", "value": {"type": "int", "value": 7}},
                {"name": "Point", "type": "struct", "value": [{"name": "x", "type": "int", "value": 1}]},
                {"name": "List", "type": "int[]", "value": [1, 2]},
                {"name": "Mixed", "type": "var[]", "value": [{"type": "bool", "value": false}]},
                {"name": "Empty", "type": "object", "value": null}
            ]"#,
        );
        assert_eq!(
            parsed,
            [
                input("Anim", PropertyValue::String("stage2".into())),
                input("Count", PropertyValue::Int(-3)),
                input("Speed", PropertyValue::Float(1.5)),
                input("On", PropertyValue::Bool(true)),
                input(
                    "Ref",
                    PropertyValue::Object {
                        form: "075039:Fallout4.esm".into(),
                        alias: Some(2)
                    }
                ),
                input(
                    "Plain",
                    PropertyValue::Object {
                        form: "000014:Fallout4.esm".into(),
                        alias: None
                    }
                ),
                input("Held", PropertyValue::Int(7)),
                input(
                    "Point",
                    PropertyValue::Struct(vec![input("x", PropertyValue::Int(1))])
                ),
                input(
                    "List",
                    PropertyValue::Array(vec![PropertyValue::Int(1), PropertyValue::Int(2)])
                ),
                input(
                    "Mixed",
                    PropertyValue::Array(vec![PropertyValue::Bool(false)])
                ),
                input("Empty", PropertyValue::None),
            ]
        );
    }

    #[test]
    fn malformed_data_is_rejected_with_its_path() {
        let cases = [
            ("{", "the property data is not valid JSON"),
            ("{}", "properties: expected a list"),
            (
                r#"[{"type": "int", "value": 1}]"#,
                "properties[0]: the field name is missing",
            ),
            (
                r#"[{"name": "A", "type": "int", "value": "x"}]"#,
                "properties[0] (A): the value does not fit the type int",
            ),
            (
                r#"[{"name": "A", "type": "int", "value": 4294967296}]"#,
                "properties[0] (A): the value does not fit the type int",
            ),
            (
                r#"[{"name": "A", "type": "matrix", "value": 1}]"#,
                "properties[0] (A): unknown type matrix",
            ),
            (
                r#"[{"name": "A", "type": "int[]", "value": [1, true]}]"#,
                "properties[0] (A)[1]: the value does not fit the type int",
            ),
            (
                r#"[{"name": "A", "type": "object", "value": {"form": "k", "alias": "x"}}]"#,
                "properties[0] (A): the alias is not an integer",
            ),
        ];
        for (json, expected) in cases {
            let message = parse_properties(json).unwrap_err().to_string();
            assert!(message.starts_with(expected), "{json}: {message}");
        }
    }
}
