//! The argument trace of watched native calls (`natives` of `OPENFO4_DIAG`): one line per call
//! with the form IDs, numbers and flags it carries. Strings are reported by length only.

use std::collections::BTreeSet;

use super::class::FunctionDef;
use super::value::{ObjectValue, Value};
use crate::diag::{DiagnosticsConfig, NativeName};

/// The most array elements a line spells out.
const MAX_ARRAY_ELEMENTS: usize = 16;

/// The natives whose calls are traced.
#[derive(Debug)]
pub(crate) struct NativeArgTrace {
    watched: BTreeSet<NativeName>,
}

/// What a line says about one call.
pub(crate) struct CallSummary<'a> {
    pub native: &'a FunctionDef,
    pub bound: bool,
    pub caller: &'a str,
    pub host: &'a str,
    pub self_value: &'a Value,
    pub args: &'a [Value],
}

impl NativeArgTrace {
    /// The trace the configuration asks for, if it asks for one.
    pub(crate) fn from_config(config: &DiagnosticsConfig) -> Option<Self> {
        config.natives.clone().map(|watched| Self { watched })
    }

    pub(crate) fn watches(&self, native: &FunctionDef) -> bool {
        self.watched
            .iter()
            .any(|name| name.is(native.script.as_str(), native.name.as_str()))
    }

    pub(crate) fn line(call: &CallSummary<'_>, form_key: &dyn Fn(ObjectValue) -> String) -> String {
        let self_form = match call.self_value {
            Value::Object(object) => form_key(*object),
            _ => String::from("-"),
        };
        let args: Vec<String> = call
            .args
            .iter()
            .map(|arg| format_value(arg, form_key))
            .collect();
        format!(
            "native: {}.{} bound={} caller={} on={} self={self_form} args=[{}]",
            call.native.script,
            call.native.name,
            call.bound,
            call.caller,
            call.host,
            args.join(", ")
        )
    }
}

/// How a value reads in a line: forms by key, strings by length, nothing of a struct but its type.
pub(crate) fn format_value(value: &Value, form_key: &dyn Fn(ObjectValue) -> String) -> String {
    match value {
        Value::None => "None".to_owned(),
        Value::Int(number) => number.to_string(),
        Value::Float(number) => format!("{number:?}"),
        Value::Bool(flag) => flag.to_string(),
        Value::Str(text) => format!("str(len={})", text.len()),
        Value::Object(object) => form_key(*object),
        Value::Struct(record) => format!("struct {}", record.type_name()),
        Value::Array(array) => {
            let array = array.borrow();
            let mut shown: Vec<String> = array
                .items
                .iter()
                .take(MAX_ARRAY_ELEMENTS)
                .map(|item| format_value(item, form_key))
                .collect();
            if array.items.len() > MAX_ARRAY_ELEMENTS {
                shown.push(format!("...+{}", array.items.len() - MAX_ARRAY_ELEMENTS));
            }
            format!("[{}]", shown.join(", "))
        }
    }
}
