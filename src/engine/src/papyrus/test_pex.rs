//! Builds compiled scripts for tests: describe a script with the constructors below and get the
//! parsed model (`build`) or the bytes of a valid file (`bytes`). The string table, the object
//! sizes and the debug section are derived.
//!
//! ```ignore
//! let bytes = script("Counter")
//!     .variable("count", "Int", int(0))
//!     .function(
//!         func("Bump")
//!             .returns("Int")
//!             .local("next", "Int")
//!             .op(Opcode::IAdd, [id("next"), id("count"), int(1)])
//!             .ret(id("next")),
//!     )
//!     .bytes();
//! ```

use std::collections::HashMap;

use super::name::Name;
use super::opcode::Opcode;
use super::pex::*;

pub fn none() -> Value {
    Value::None
}

pub fn id(name: &str) -> Value {
    Value::Identifier(Name::new(name))
}

pub fn string(text: &str) -> Value {
    Value::String(text.into())
}

pub fn int(value: i32) -> Value {
    Value::Integer(value)
}

pub fn float(value: f32) -> Value {
    Value::Float(value)
}

pub fn boolean(value: bool) -> Value {
    Value::Bool(value)
}

pub fn typed(name: &str, type_name: &str) -> TypedName {
    TypedName {
        name: name.into(),
        type_name: type_name.into(),
    }
}

pub fn instruction(
    opcode: Opcode,
    operands: impl IntoIterator<Item = Value>,
    varargs: impl IntoIterator<Item = Value>,
) -> Instruction {
    let operands: Vec<Value> = operands.into_iter().collect();
    let varargs: Vec<Value> = varargs.into_iter().collect();
    assert_eq!(
        operands.len(),
        opcode.operand_count(),
        "{opcode} takes {} operands",
        opcode.operand_count()
    );
    assert!(
        opcode.has_varargs() || varargs.is_empty(),
        "{opcode} takes no varargs"
    );
    Instruction {
        opcode,
        operands,
        varargs,
    }
}

#[derive(Debug, Clone)]
pub struct FunctionBuilder {
    function: Function,
}

pub fn func(name: &str) -> FunctionBuilder {
    FunctionBuilder {
        function: Function {
            name: name.into(),
            return_type: "None".into(),
            doc: String::new(),
            user_flags: 0,
            is_global: false,
            is_native: false,
            params: Vec::new(),
            locals: Vec::new(),
            instructions: Vec::new(),
            lines: None,
        },
    }
}

impl FunctionBuilder {
    pub fn returns(mut self, type_name: &str) -> Self {
        self.function.return_type = type_name.into();
        self
    }

    pub fn doc(mut self, doc: &str) -> Self {
        self.function.doc = doc.to_owned();
        self
    }

    pub fn global(mut self) -> Self {
        self.function.is_global = true;
        self
    }

    pub fn native(mut self) -> Self {
        self.function.is_native = true;
        self
    }

    pub fn param(mut self, name: &str, type_name: &str) -> Self {
        self.function.params.push(typed(name, type_name));
        self
    }

    pub fn local(mut self, name: &str, type_name: &str) -> Self {
        self.function.locals.push(typed(name, type_name));
        self
    }

    /// Declares the local unless the function already has a parameter or local of that name.
    pub fn ensure_local(self, name: &str, type_name: &str) -> Self {
        let declared = Name::new(name);
        let known = self
            .function
            .params
            .iter()
            .chain(&self.function.locals)
            .any(|slot| slot.name == declared);
        if known {
            self
        } else {
            self.local(name, type_name)
        }
    }

    /// Appends an instruction without varargs; panics when the operand count is wrong.
    pub fn op(mut self, opcode: Opcode, operands: impl IntoIterator<Item = Value>) -> Self {
        self.function
            .instructions
            .push(instruction(opcode, operands, []));
        self
    }

    pub fn call(
        mut self,
        opcode: Opcode,
        operands: impl IntoIterator<Item = Value>,
        varargs: impl IntoIterator<Item = Value>,
    ) -> Self {
        self.function
            .instructions
            .push(instruction(opcode, operands, varargs));
        self
    }

    pub fn ret(self, value: Value) -> Self {
        self.op(Opcode::Return, [value])
    }

    /// Records the source line of every instruction in the debug section.
    pub fn lines(mut self, lines: &[u16]) -> Self {
        self.function.lines = Some(lines.to_vec());
        self
    }
}

#[derive(Debug, Clone)]
pub struct ObjectBuilder {
    object: Object,
    user_flags: Vec<UserFlag>,
    property_groups: Vec<PropertyGroup>,
    struct_orders: Vec<StructOrder>,
    debug_forced: bool,
}

pub fn script(name: &str) -> ObjectBuilder {
    ObjectBuilder {
        object: Object {
            name: name.into(),
            parent: "".into(),
            doc: String::new(),
            is_const: false,
            user_flags: 0,
            auto_state: "".into(),
            structs: Vec::new(),
            variables: Vec::new(),
            properties: Vec::new(),
            states: Vec::new(),
        },
        user_flags: Vec::new(),
        property_groups: Vec::new(),
        struct_orders: Vec::new(),
        debug_forced: false,
    }
}

impl ObjectBuilder {
    pub fn parent(mut self, parent: &str) -> Self {
        self.object.parent = parent.into();
        self
    }

    pub fn doc(mut self, doc: &str) -> Self {
        self.object.doc = doc.to_owned();
        self
    }

    pub fn constant(mut self) -> Self {
        self.object.is_const = true;
        self
    }

    pub fn user_flags(mut self, flags: u32) -> Self {
        self.object.user_flags = flags;
        self
    }

    pub fn auto_state(mut self, state: &str) -> Self {
        self.object.auto_state = state.into();
        self
    }

    pub fn user_flag(mut self, name: &str, bit: u8) -> Self {
        self.user_flags.push(UserFlag {
            name: name.into(),
            bit,
        });
        self
    }

    /// Adds a struct of `(name, type, default)` members.
    pub fn struct_def(mut self, name: &str, members: &[(&str, &str, Value)]) -> Self {
        self.object.structs.push(StructDef {
            name: name.into(),
            members: members
                .iter()
                .map(|(member, type_name, default)| StructMember {
                    name: (*member).into(),
                    type_name: (*type_name).into(),
                    user_flags: 0,
                    default: default.clone(),
                    is_const: false,
                    doc: String::new(),
                })
                .collect(),
        });
        self
    }

    pub fn variable(mut self, name: &str, type_name: &str, default: Value) -> Self {
        self.object.variables.push(Variable {
            name: name.into(),
            type_name: type_name.into(),
            user_flags: 0,
            default,
            is_const: false,
        });
        self
    }

    /// A readable and writable property backed by `variable`.
    pub fn auto_property(self, name: &str, type_name: &str, variable: &str) -> Self {
        self.property(Property {
            name: name.into(),
            type_name: type_name.into(),
            doc: String::new(),
            user_flags: 0,
            flags: PROPERTY_READ | PROPERTY_WRITE | PROPERTY_AUTO,
            kind: PropertyKind::Auto {
                variable: variable.into(),
            },
        })
    }

    /// A property implemented by script code; the flags follow the accessors given.
    pub fn accessor_property(
        self,
        name: &str,
        type_name: &str,
        getter: Option<FunctionBuilder>,
        setter: Option<FunctionBuilder>,
    ) -> Self {
        let named = |builder: FunctionBuilder| {
            Box::new(Function {
                name: name.into(),
                ..builder.function
            })
        };
        let getter = getter.map(named);
        let setter = setter.map(named);
        let flags = if getter.is_some() { PROPERTY_READ } else { 0 }
            | if setter.is_some() { PROPERTY_WRITE } else { 0 };
        self.property(Property {
            name: name.into(),
            type_name: type_name.into(),
            doc: String::new(),
            user_flags: 0,
            flags,
            kind: PropertyKind::Accessors { getter, setter },
        })
    }

    pub fn property(mut self, property: Property) -> Self {
        self.object.properties.push(property);
        self
    }

    /// Adds functions to the state `state` (empty for the default state), creating it on first use.
    pub fn state(
        mut self,
        state: &str,
        functions: impl IntoIterator<Item = FunctionBuilder>,
    ) -> Self {
        let functions = functions.into_iter().map(|builder| builder.function);
        let name = Name::from(state);
        match self.object.states.iter_mut().find(|s| s.name == name) {
            Some(existing) => existing.functions.extend(functions),
            None => self.object.states.push(State {
                name,
                functions: functions.collect(),
            }),
        }
        self
    }

    /// Adds a function to the default state.
    pub fn function(self, function: FunctionBuilder) -> Self {
        self.state("", [function])
    }

    pub fn property_group(mut self, group: PropertyGroup) -> Self {
        self.property_groups.push(group);
        self
    }

    pub fn struct_order(mut self, order: StructOrder) -> Self {
        self.struct_orders.push(order);
        self
    }

    /// Writes a debug section even when no function has line numbers.
    pub fn with_debug(mut self) -> Self {
        self.debug_forced = true;
        self
    }

    pub fn build(self) -> PexFile {
        file_of([self])
    }

    pub fn bytes(self) -> Vec<u8> {
        write(&self.build()).bytes
    }
}

/// A file holding all of `builders` as its objects.
pub fn file_of(builders: impl IntoIterator<Item = ObjectBuilder>) -> PexFile {
    let builders: Vec<_> = builders.into_iter().collect();
    let mut debug_functions = Vec::new();
    for builder in &builders {
        debug_functions.extend(debug_records(&builder.object));
    }
    let wants_debug = !debug_functions.is_empty()
        || builders.iter().any(|b| {
            b.debug_forced || !b.property_groups.is_empty() || !b.struct_orders.is_empty()
        });
    let debug = wants_debug.then(|| DebugInfo {
        modification_time: 0x0123_4567_89AB_CDEF,
        functions: debug_functions,
        property_groups: builders
            .iter()
            .flat_map(|b| b.property_groups.clone())
            .collect(),
        struct_orders: builders
            .iter()
            .flat_map(|b| b.struct_orders.clone())
            .collect(),
    });
    PexFile {
        header: Header {
            major: MAJOR_VERSION,
            minor: MINOR_VERSION,
            game_id: GAME_ID,
            compile_time: 1_700_000_000,
            source_file: "Source.psc".to_owned(),
            user_name: "user".to_owned(),
            machine_name: "machine".to_owned(),
        },
        debug,
        user_flags: builders.iter().flat_map(|b| b.user_flags.clone()).collect(),
        objects: builders.into_iter().map(|b| b.object).collect(),
    }
}

fn debug_records(object: &Object) -> Vec<DebugFunction> {
    let mut records = Vec::new();
    let mut record = |state: &Name, function: &Function, kind: u8| {
        if let Some(lines) = &function.lines {
            records.push(DebugFunction {
                object: object.name.clone(),
                state: state.clone(),
                function: function.name.clone(),
                kind,
                lines: lines.clone(),
            });
        }
    };
    for state in &object.states {
        for function in &state.functions {
            record(&state.name, function, FUNCTION_KIND);
        }
    }
    for property in &object.properties {
        if let PropertyKind::Accessors { getter, setter } = &property.kind {
            let default_state = Name::new("");
            if let Some(getter) = getter {
                record(&default_state, getter, GETTER_KIND);
            }
            if let Some(setter) = setter {
                record(&default_state, setter, SETTER_KIND);
            }
        }
    }
    records
}

/// Serialised bytes plus the offsets of the fields that tests corrupt.
pub struct Written {
    pub bytes: Vec<u8>,
    /// The offset of the size field of each object.
    pub object_size_offsets: Vec<usize>,
}

pub fn write(file: &PexFile) -> Written {
    let mut body = Body::default();
    body.debug(file.debug.as_ref());
    body.list(&file.user_flags, |body, flag| {
        body.name(&flag.name);
        body.u8(flag.bit);
    });
    body.list(&file.objects, Body::object);

    let mut bytes = Vec::new();
    let header = &file.header;
    bytes.extend(MAGIC.to_le_bytes());
    bytes.push(header.major);
    bytes.push(header.minor);
    bytes.extend(header.game_id.to_le_bytes());
    bytes.extend(header.compile_time.to_le_bytes());
    for text in [&header.source_file, &header.user_name, &header.machine_name] {
        put_string(&mut bytes, text);
    }
    bytes.extend(u16::try_from(body.table.len()).unwrap().to_le_bytes());
    for text in &body.table {
        put_string(&mut bytes, text);
    }
    let body_start = bytes.len();
    bytes.extend(&body.out);
    Written {
        bytes,
        object_size_offsets: body
            .object_size_offsets
            .iter()
            .map(|offset| body_start + offset)
            .collect(),
    }
}

fn put_string(out: &mut Vec<u8>, text: &str) {
    out.extend(u16::try_from(text.len()).unwrap().to_le_bytes());
    out.extend(text.as_bytes());
}

#[derive(Default)]
struct Body {
    out: Vec<u8>,
    table: Vec<String>,
    indices: HashMap<String, u16>,
    object_size_offsets: Vec<usize>,
}

impl Body {
    fn u8(&mut self, value: u8) {
        self.out.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.out.extend(value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.out.extend(value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.out.extend(value.to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        let next = u16::try_from(self.table.len()).unwrap();
        let index = *self.indices.entry(text.to_owned()).or_insert(next);
        if index == next {
            self.table.push(text.to_owned());
        }
        self.u16(index);
    }

    fn name(&mut self, name: &Name) {
        self.text(name.as_str());
    }

    fn len(&mut self, len: usize) {
        self.u16(u16::try_from(len).unwrap());
    }

    fn list<T>(&mut self, items: &[T], mut write_item: impl FnMut(&mut Self, &T)) {
        self.len(items.len());
        for item in items {
            write_item(self, item);
        }
    }

    fn names(&mut self, names: &[Name]) {
        self.list(names, Body::name);
    }

    fn debug(&mut self, debug: Option<&DebugInfo>) {
        let Some(debug) = debug else {
            return self.u8(0);
        };
        self.u8(1);
        self.u64(debug.modification_time);
        self.list(&debug.functions, |body, function| {
            body.name(&function.object);
            body.name(&function.state);
            body.name(&function.function);
            body.u8(function.kind);
            body.len(function.lines.len());
            for line in &function.lines {
                body.u16(*line);
            }
        });
        self.list(&debug.property_groups, |body, group| {
            body.name(&group.object);
            body.name(&group.name);
            body.text(&group.doc);
            body.u32(group.user_flags);
            body.names(&group.properties);
        });
        self.list(&debug.struct_orders, |body, order| {
            body.name(&order.object);
            body.name(&order.name);
            body.names(&order.members);
        });
    }

    fn object(&mut self, object: &Object) {
        self.name(&object.name);
        let size_at = self.out.len();
        self.object_size_offsets.push(size_at);
        self.u32(0);
        let data_start = self.out.len();
        self.name(&object.parent);
        self.text(&object.doc);
        self.u8(u8::from(object.is_const));
        self.u32(object.user_flags);
        self.name(&object.auto_state);
        self.list(&object.structs, Body::struct_def);
        self.list(&object.variables, Body::variable);
        self.list(&object.properties, Body::property);
        self.list(&object.states, |body, state| {
            body.name(&state.name);
            body.list(&state.functions, |body, function| {
                body.name(&function.name);
                body.function_body(function);
            });
        });
        let size = u32::try_from(self.out.len() - data_start + size_of::<u32>()).unwrap();
        self.out[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
    }

    fn struct_def(&mut self, def: &StructDef) {
        self.name(&def.name);
        self.list(&def.members, |body, member| {
            body.name(&member.name);
            body.name(&member.type_name);
            body.u32(member.user_flags);
            body.value(&member.default);
            body.u8(u8::from(member.is_const));
            body.text(&member.doc);
        });
    }

    fn variable(&mut self, variable: &Variable) {
        self.name(&variable.name);
        self.name(&variable.type_name);
        self.u32(variable.user_flags);
        self.value(&variable.default);
        self.u8(u8::from(variable.is_const));
    }

    fn property(&mut self, property: &Property) {
        self.name(&property.name);
        self.name(&property.type_name);
        self.text(&property.doc);
        self.u32(property.user_flags);
        self.u8(property.flags);
        match &property.kind {
            PropertyKind::Auto { variable } => self.name(variable),
            PropertyKind::Accessors { getter, setter } => {
                for function in getter.iter().chain(setter) {
                    self.function_body(function);
                }
            }
        }
    }

    fn function_body(&mut self, function: &Function) {
        self.name(&function.return_type);
        self.text(&function.doc);
        self.u32(function.user_flags);
        self.u8(if function.is_global {
            FUNCTION_GLOBAL
        } else {
            0
        } | if function.is_native {
            FUNCTION_NATIVE
        } else {
            0
        });
        for typed in [&function.params, &function.locals] {
            self.list(typed, |body, item| {
                body.name(&item.name);
                body.name(&item.type_name);
            });
        }
        self.list(&function.instructions, Body::instruction);
    }

    fn instruction(&mut self, instruction: &Instruction) {
        self.u8(instruction.opcode.byte());
        for operand in &instruction.operands {
            self.value(operand);
        }
        if instruction.opcode.has_varargs() {
            self.value(&Value::Integer(
                i32::try_from(instruction.varargs.len()).unwrap(),
            ));
            for value in &instruction.varargs {
                self.value(value);
            }
        }
    }

    fn value(&mut self, value: &Value) {
        match value {
            Value::None => self.u8(0),
            Value::Identifier(name) => {
                self.u8(1);
                self.name(name);
            }
            Value::String(text) => {
                self.u8(2);
                self.text(text);
            }
            Value::Integer(number) => {
                self.u8(3);
                self.out.extend(number.to_le_bytes());
            }
            Value::Float(number) => {
                self.u8(4);
                self.out.extend(number.to_le_bytes());
            }
            Value::Bool(flag) => {
                self.u8(5);
                self.u8(u8::from(*flag));
            }
        }
    }
}
