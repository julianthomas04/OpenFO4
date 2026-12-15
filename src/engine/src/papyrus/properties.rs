//! Property values from the attachment data of a form, turned into script values when an
//! instance is created.
//!
//! The installer writes the values as JSON (see `script_attachments.properties` in
//! `esm_schema.sql`): a list of `{"name", "flags", "type", "value"}` entries. `type` is `none`,
//! `object`, `string`, `int`, `float`, `bool`, `variable` or `struct`, or one of those with
//! `_array` appended. An object is `{"form_key": <form key or null>, "alias": <id, -1 for none>}`,
//! a struct is a list of entries of its members, a struct array a list of such lists, any other
//! array a list of element values; a float may be `"NaN"`, `"Infinity"` or `"-Infinity"`. Only
//! [`parse_properties`] knows this shape, so a change of the installer format is contained here.

use serde_json::Value as Json;

use super::class::ScriptClass;
use super::library::Library;
use super::name::Name;
use super::object::FormTable;
use super::types::TypeRef;
use super::value::{self, ArrayRef, ObjectValue, StructRef, Value};

const ARRAY_SUFFIX: &str = "_array";
/// The entry flag of a property the record marks removed.
const REMOVED_FLAG: i64 = 2;
/// The alias id the installer writes for an object that names no quest alias.
const NO_ALIAS: i64 = -1;

#[derive(Debug, Clone, PartialEq)]
pub struct PropertyInput {
    pub name: String,
    pub value: PropertyValue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    None,
    /// A form by key; with an alias id the value is that alias of the quest the key names.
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
///
/// ASSUMED: an entry flagged removed carries no value, so it is left out; the property keeps the
/// value it has without it.
pub fn parse_properties(json: &str) -> Result<Vec<PropertyInput>, PropertyError> {
    let document: Json =
        serde_json::from_str(json).map_err(|error| PropertyError::Json(error.to_string()))?;
    entries(&document, "properties")
}

fn entries(json: &Json, path: &str) -> Result<Vec<PropertyInput>, PropertyError> {
    let list = json
        .as_array()
        .ok_or_else(|| shape(path, "expected a list"))?;
    let mut parsed = Vec::with_capacity(list.len());
    for (index, entry) in list.iter().enumerate() {
        let path = format!("{path}[{index}]");
        let name = text_field(entry, "name", &path)?;
        let path = format!("{path} ({name})");
        if is_removed(entry, &path)? {
            continue;
        }
        let ty = text_field(entry, "type", &path)?;
        let value = typed_value(&ty, entry.get("value").unwrap_or(&Json::Null), &path)?;
        parsed.push(PropertyInput { name, value });
    }
    Ok(parsed)
}

fn is_removed(entry: &Json, path: &str) -> Result<bool, PropertyError> {
    match entry.get("flags") {
        None | Some(Json::Null) => Ok(false),
        Some(flags) => flags
            .as_i64()
            .map(|flags| flags & REMOVED_FLAG != 0)
            .ok_or_else(|| shape(path, "the flags are not an integer")),
    }
}

fn typed_value(ty: &str, json: &Json, path: &str) -> Result<PropertyValue, PropertyError> {
    if json.is_null() {
        return Ok(PropertyValue::None);
    }
    let ty = ty.to_ascii_lowercase();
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
    match ty.as_str() {
        "none" => Ok(PropertyValue::None),
        "object" => object_value(json, path),
        "string" => json
            .as_str()
            .map(|text| PropertyValue::String(text.to_owned()))
            .ok_or_else(mismatch),
        "int" => json
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .map(PropertyValue::Int)
            .ok_or_else(mismatch),
        "float" => float_value(json)
            .map(PropertyValue::Float)
            .ok_or_else(mismatch),
        "bool" => json.as_bool().map(PropertyValue::Bool).ok_or_else(mismatch),
        "variable" => Err(shape(
            path,
            "a variable holds a raw value whose type the data does not say",
        )),
        "struct" => entries(json, path).map(PropertyValue::Struct),
        _ => Err(shape(path, &format!("unknown type {ty}"))),
    }
}

fn object_value(json: &Json, path: &str) -> Result<PropertyValue, PropertyError> {
    let form = match json.get("form_key") {
        Some(Json::String(key)) => key.clone(),
        Some(Json::Null) => return Ok(PropertyValue::None),
        _ => return Err(shape(path, "the field form_key is missing or not text")),
    };
    let alias = match json.get("alias") {
        None | Some(Json::Null) => None,
        Some(alias) => {
            let id = alias
                .as_i64()
                .ok_or_else(|| shape(path, "the alias is not an integer"))?;
            if id == NO_ALIAS {
                None
            } else {
                Some(i32::try_from(id).map_err(|_| shape(path, "the alias is out of range"))?)
            }
        }
    };
    Ok(PropertyValue::Object { form, alias })
}

/// A number, or the installer's text for a float JSON cannot hold.
fn float_value(json: &Json) -> Option<f32> {
    match json {
        Json::String(text) => match text.as_str() {
            "NaN" => Some(f32::NAN),
            "Infinity" => Some(f32::INFINITY),
            "-Infinity" => Some(f32::NEG_INFINITY),
            _ => None,
        },
        _ => json.as_f64().map(|number| number as f32),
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

impl PropertyValue {
    /// Whether the value is or holds a quest alias, which [`to_value`] turns into None: the host
    /// resolves the aliases it knows before it attaches.
    pub(crate) fn names_alias(&self) -> bool {
        match self {
            Self::Object { alias, .. } => alias.is_some(),
            Self::Array(items) => items.iter().any(Self::names_alias),
            Self::Struct(members) => members.iter().any(|member| member.value.names_alias()),
            Self::None | Self::String(_) | Self::Int(_) | Self::Float(_) | Self::Bool(_) => false,
        }
    }
}

/// A property value as a script value of the declared type. Objects become forms looked up by
/// key (an unknown key gets a form the host has not reported); scalars are cast to the type.
///
/// An alias value that reaches here is one the host could not resolve to an alias form (it
/// resolves the others before attaching): it becomes None, as the
/// quest form the value names is not the alias.
pub(crate) fn to_value(
    input: &PropertyValue,
    ty: &TypeRef,
    library: &mut Library,
    forms: &mut FormTable,
) -> Value {
    let scalar = |literal: Value| value::coerce_literal(literal, ty);
    match (input, ty) {
        (PropertyValue::None | PropertyValue::Object { alias: Some(_), .. }, _) => {
            ty.default_value()
        }
        (PropertyValue::Object { form, alias: None }, _) => {
            let handle = forms.by_key(form);
            if let Some(native) = declared_native_type(ty, library) {
                forms.note_declared_native_type(handle, &native, |declared| {
                    implied_type(declared, library)
                });
            }
            Value::Object(ObjectValue {
                form: handle,
                instance: None,
            })
        }
        (PropertyValue::String(text), _) => scalar(Value::string(text)),
        (PropertyValue::Int(number), _) => scalar(Value::Int(*number)),
        (PropertyValue::Float(number), _) => scalar(Value::Float(*number)),
        (PropertyValue::Bool(flag), _) => scalar(Value::Bool(*flag)),
        (PropertyValue::Struct(members), TypeRef::Struct(name)) => {
            let Some(struct_type) = library.struct_type(name) else {
                tracing::warn!(target: super::LOG_TARGET, "papyrus: the struct type {name} of a property does not exist");
                return Value::None;
            };
            let structure = StructRef::new(struct_type);
            for member in members {
                let member_name = Name::new(&member.name);
                let Some(index) = structure.borrow().ty.member_index(&member_name) else {
                    tracing::warn!(target: super::LOG_TARGET, "papyrus: the struct {name} has no member {member_name}");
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
            tracing::warn!(target: super::LOG_TARGET, "papyrus: a property value does not fit the declared type {ty}");
            ty.default_value()
        }
    }
}

/// The native base of an object type: a property declaring a script type (`MQ101Script`) tells
/// that the form is of the native type that script extends (`Quest`), not that the machine has
/// an instance of the script for it.
fn declared_native_type(ty: &TypeRef, library: &mut Library) -> Option<Name> {
    let TypeRef::Object(declared) = ty else {
        return None;
    };
    let class = library.class(declared).ok()?;
    class.native_base().map(|native| native.name.clone())
}

/// The type a form declared as each of `declared` has: the most derived of them when they lie on
/// one inheritance chain.
///
/// ASSUMED: declarations off one chain contradict each other, so one of them is wrong; their
/// nearest common ancestor is what the form is whichever one is right.
fn implied_type(declared: &[Name], library: &mut Library) -> Option<Name> {
    let classes: Vec<_> = declared
        .iter()
        .filter_map(|name| library.class(name).ok())
        .collect();
    let extends_all =
        |candidate: &ScriptClass| classes.iter().all(|class| candidate.extends(&class.name));
    if let Some(most_derived) = classes.iter().find(|class| extends_all(class)) {
        return Some(most_derived.name.clone());
    }
    classes
        .first()?
        .chain()
        .find(|ancestor| classes.iter().all(|class| class.extends(&ancestor.name)))
        .map(|ancestor| ancestor.name.clone())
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
    fn every_type_the_installer_writes_parses() {
        let parsed = parse(
            r#"[
                {"name": "Anim", "flags": 1, "type": "string", "value": "stage2"},
                {"name": "Count", "flags": 1, "type": "int", "value": -3},
                {"name": "Speed", "flags": 1, "type": "float", "value": 1.5},
                {"name": "Far", "flags": 1, "type": "float", "value": "-Infinity"},
                {"name": "On", "flags": 1, "type": "bool", "value": true},
                {"name": "Ref", "flags": 1, "type": "object", "value": {"form_key": "075039:Fallout4.esm", "alias": 2}},
                {"name": "Plain", "flags": 1, "type": "object", "value": {"form_key": "000014:Fallout4.esm", "alias": -1}},
                {"name": "Nobody", "flags": 1, "type": "object", "value": {"form_key": null, "alias": -1}},
                {"name": "Nothing", "flags": 1, "type": "none", "value": null},
                {"name": "Point", "flags": 1, "type": "struct", "value": [{"name": "x", "flags": 1, "type": "int", "value": 1}]},
                {"name": "List", "flags": 1, "type": "int_array", "value": [1, 2]},
                {"name": "Refs", "flags": 1, "type": "object_array", "value": [{"form_key": "0A77B4:Fallout4.esm", "alias": -1}]},
                {"name": "Points", "flags": 1, "type": "struct_array", "value": [[{"name": "x", "flags": 1, "type": "int", "value": 2}]]}
            ]"#,
        );
        let object = |form: &str, alias| PropertyValue::Object {
            form: form.into(),
            alias,
        };
        assert_eq!(
            parsed,
            [
                input("Anim", PropertyValue::String("stage2".into())),
                input("Count", PropertyValue::Int(-3)),
                input("Speed", PropertyValue::Float(1.5)),
                input("Far", PropertyValue::Float(f32::NEG_INFINITY)),
                input("On", PropertyValue::Bool(true)),
                input("Ref", object("075039:Fallout4.esm", Some(2))),
                input("Plain", object("000014:Fallout4.esm", None)),
                input("Nobody", PropertyValue::None),
                input("Nothing", PropertyValue::None),
                input(
                    "Point",
                    PropertyValue::Struct(vec![input("x", PropertyValue::Int(1))])
                ),
                input(
                    "List",
                    PropertyValue::Array(vec![PropertyValue::Int(1), PropertyValue::Int(2)])
                ),
                input(
                    "Refs",
                    PropertyValue::Array(vec![object("0A77B4:Fallout4.esm", None)])
                ),
                input(
                    "Points",
                    PropertyValue::Array(vec![PropertyValue::Struct(vec![input(
                        "x",
                        PropertyValue::Int(2)
                    )])])
                ),
            ]
        );
    }

    #[test]
    fn an_entry_flagged_removed_is_left_out() {
        let parsed = parse(
            r#"[
                {"name": "Gone", "flags": 3, "type": "int", "value": 1},
                {"name": "Kept", "flags": 1, "type": "int", "value": 2}
            ]"#,
        );
        assert_eq!(parsed, [input("Kept", PropertyValue::Int(2))]);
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
                r#"[{"name": "A", "type": "float", "value": "fast"}]"#,
                "properties[0] (A): the value does not fit the type float",
            ),
            (
                r#"[{"name": "A", "type": "matrix", "value": 1}]"#,
                "properties[0] (A): unknown type matrix",
            ),
            (
                r#"[{"name": "A", "type": "int_array", "value": [1, true]}]"#,
                "properties[0] (A)[1]: the value does not fit the type int",
            ),
            (
                r#"[{"name": "A", "type": "object", "value": {"form_key": "k", "alias": "x"}}]"#,
                "properties[0] (A): the alias is not an integer",
            ),
            (
                r#"[{"name": "A", "type": "object", "value": {"form": "k"}}]"#,
                "properties[0] (A): the field form_key is missing",
            ),
            (
                r#"[{"name": "A", "type": "variable", "value": 7}]"#,
                "properties[0] (A): a variable holds a raw value",
            ),
            (
                r#"[{"name": "A", "flags": "x", "type": "int", "value": 1}]"#,
                "properties[0] (A): the flags are not an integer",
            ),
        ];
        for (json, expected) in cases {
            let message = parse_properties(json).unwrap_err().to_string();
            assert!(message.starts_with(expected), "{json}: {message}");
        }
    }
}
