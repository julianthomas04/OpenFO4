//! The compiled script format of Fallout 4 (`.pex`, version 3.9, game id 2), resolved into
//! plain data: every string index of the file is replaced by the string it names.

use std::rc::Rc;

use super::error::{PexError, PexErrorKind};
use super::name::Name;
use super::opcode::Opcode;
use super::reader::{Reader, StringTable};

pub const MAGIC: u32 = 0xFA57_C0DE;
pub const MAJOR_VERSION: u8 = 3;
pub const MINOR_VERSION: u8 = 9;
pub const GAME_ID: u16 = 2;

pub const FUNCTION_KIND: u8 = 0;
pub const GETTER_KIND: u8 = 1;
pub const SETTER_KIND: u8 = 2;

pub const PROPERTY_READ: u8 = 1;
pub const PROPERTY_WRITE: u8 = 2;
pub const PROPERTY_AUTO: u8 = 4;

pub const FUNCTION_GLOBAL: u8 = 1;
pub const FUNCTION_NATIVE: u8 = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct PexFile {
    pub header: Header,
    pub debug: Option<DebugInfo>,
    pub user_flags: Vec<UserFlag>,
    pub objects: Vec<Object>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub major: u8,
    pub minor: u8,
    pub game_id: u16,
    pub compile_time: u64,
    pub source_file: String,
    pub user_name: String,
    pub machine_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserFlag {
    pub name: Name,
    pub bit: u8,
}

/// The debug section as stored. The line numbers of a function are also attached to the
/// [`Function`] they belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugInfo {
    pub modification_time: u64,
    pub functions: Vec<DebugFunction>,
    pub property_groups: Vec<PropertyGroup>,
    pub struct_orders: Vec<StructOrder>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugFunction {
    pub object: Name,
    /// Empty for the default state.
    pub state: Name,
    pub function: Name,
    /// [`FUNCTION_KIND`], [`GETTER_KIND`] or [`SETTER_KIND`]; any other value is kept as read.
    pub kind: u8,
    /// The source line of every instruction of the function.
    pub lines: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyGroup {
    pub object: Name,
    pub name: Name,
    pub doc: String,
    pub user_flags: u32,
    pub properties: Vec<Name>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructOrder {
    pub object: Name,
    pub name: Name,
    pub members: Vec<Name>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    pub name: Name,
    /// Empty when the script extends nothing.
    pub parent: Name,
    pub doc: String,
    pub is_const: bool,
    pub user_flags: u32,
    /// Empty when the script has no auto state.
    pub auto_state: Name,
    pub structs: Vec<StructDef>,
    pub variables: Vec<Variable>,
    pub properties: Vec<Property>,
    pub states: Vec<State>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructDef {
    pub name: Name,
    pub members: Vec<StructMember>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructMember {
    pub name: Name,
    pub type_name: Name,
    pub user_flags: u32,
    pub default: Value,
    pub is_const: bool,
    pub doc: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub name: Name,
    pub type_name: Name,
    pub user_flags: u32,
    pub default: Value,
    pub is_const: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Property {
    pub name: Name,
    pub type_name: Name,
    pub doc: String,
    pub user_flags: u32,
    /// [`PROPERTY_READ`], [`PROPERTY_WRITE`] and [`PROPERTY_AUTO`] as stored.
    pub flags: u8,
    pub kind: PropertyKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyKind {
    /// Backed by the named variable of the object.
    Auto { variable: Name },
    /// Backed by script code. The accessors are named after the property.
    Accessors {
        getter: Option<Box<Function>>,
        setter: Option<Box<Function>>,
    },
}

impl Property {
    pub fn is_readable(&self) -> bool {
        self.flags & PROPERTY_READ != 0
    }

    pub fn is_writable(&self) -> bool {
        self.flags & PROPERTY_WRITE != 0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// Empty for the default state.
    pub name: Name,
    pub functions: Vec<Function>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    /// The property name for the accessor of a property.
    pub name: Name,
    pub return_type: Name,
    pub doc: String,
    pub user_flags: u32,
    pub is_global: bool,
    pub is_native: bool,
    pub params: Vec<TypedName>,
    pub locals: Vec<TypedName>,
    pub instructions: Vec<Instruction>,
    /// The source line of every instruction, when the file has debug info for this function.
    pub lines: Option<Vec<u16>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedName {
    pub name: Name,
    pub type_name: Name,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Instruction {
    pub opcode: Opcode,
    /// The fixed operands of the opcode, in file order.
    pub operands: Vec<Value>,
    /// The arguments of a call; empty for every other opcode.
    pub varargs: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    /// A variable, parameter, local or temporary, or a name used as an operand.
    Identifier(Name),
    /// A string literal, case-sensitive.
    String(Rc<str>),
    Integer(i32),
    Float(f32),
    Bool(bool),
}

impl Value {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Value::None => "none",
            Value::Identifier(_) => "identifier",
            Value::String(_) => "string",
            Value::Integer(_) => "integer",
            Value::Float(_) => "float",
            Value::Bool(_) => "bool",
        }
    }
}

impl PexFile {
    /// Parses a complete compiled script. Fails on malformed, truncated or oversized input and
    /// never panics.
    pub fn parse(bytes: &[u8]) -> Result<PexFile, PexError> {
        let mut reader = Reader::new(bytes);
        let header = parse_header(&mut reader)?;
        let table = StringTable::new(&reader.list("string table entry", |r| r.string("string"))?);
        let parser = Parser { table: &table };
        let mut debug = parser.debug_info(&mut reader)?;
        let user_flags = reader.list("user flag", |r| parser.user_flag(r))?;
        let mut objects = reader.list("object", |r| parser.object(r))?;
        if reader.remaining() > 0 {
            return Err(reader.error(PexErrorKind::TrailingBytes {
                count: reader.remaining(),
            }));
        }
        if let Some(debug) = &mut debug {
            attach_lines(debug, &mut objects);
        }
        Ok(PexFile {
            header,
            debug,
            user_flags,
            objects,
        })
    }

    pub fn object(&self, name: &Name) -> Option<&Object> {
        self.objects.iter().find(|object| &object.name == name)
    }

    pub fn functions(&self) -> impl Iterator<Item = &Function> {
        self.objects.iter().flat_map(Object::functions)
    }
}

/// Type names that name no script.
const BUILTIN_TYPES: [&str; 6] = ["none", "int", "float", "bool", "string", "var"];

/// The script a type name refers to: the element type of an array, the script of a struct type
/// (`Script#Struct`); `None` for a built-in type.
fn script_of_type(type_name: &str) -> Option<&str> {
    let element = type_name.strip_suffix("[]").unwrap_or(type_name);
    let script = element
        .split_once('#')
        .map_or(element, |(script, _)| script);
    (!script.is_empty()
        && !BUILTIN_TYPES
            .iter()
            .any(|builtin| script.eq_ignore_ascii_case(builtin)))
    .then_some(script)
}

impl Object {
    /// The other scripts the object's code can reach: the types of its variables, properties,
    /// struct members, parameters, locals and return values, and the scripts it calls global
    /// functions of; each once (case-insensitive), in first-use order, its own name and its
    /// parent left out.
    pub fn referenced_scripts(&self) -> Vec<String> {
        let functions = self.functions().collect::<Vec<_>>();
        let types = self
            .variables
            .iter()
            .map(|variable| &variable.type_name)
            .chain(self.properties.iter().map(|property| &property.type_name))
            .chain(
                self.structs
                    .iter()
                    .flat_map(|def| def.members.iter().map(|member| &member.type_name)),
            )
            .chain(functions.iter().flat_map(|function| {
                std::iter::once(&function.return_type).chain(
                    function
                        .params
                        .iter()
                        .chain(&function.locals)
                        .map(|typed| &typed.type_name),
                )
            }))
            .filter_map(|type_name| script_of_type(type_name.as_str()));
        let called = functions
            .iter()
            .flat_map(|function| &function.instructions)
            .filter(|instruction| instruction.opcode == super::opcode::Opcode::CallStatic)
            .filter_map(|instruction| match instruction.operands.first() {
                Some(Value::Identifier(script)) => Some(script.as_str()),
                _ => None,
            });
        let mut scripts: Vec<String> = Vec::new();
        for script in types.chain(called) {
            let known = script.eq_ignore_ascii_case(self.name.as_str())
                || script.eq_ignore_ascii_case(self.parent.as_str())
                || scripts.iter().any(|seen| seen.eq_ignore_ascii_case(script));
            if !known {
                scripts.push(script.to_owned());
            }
        }
        scripts
    }

    pub fn state(&self, name: &Name) -> Option<&State> {
        self.states.iter().find(|state| &state.name == name)
    }

    pub fn variable(&self, name: &Name) -> Option<&Variable> {
        self.variables
            .iter()
            .find(|variable| &variable.name == name)
    }

    pub fn property(&self, name: &Name) -> Option<&Property> {
        self.properties
            .iter()
            .find(|property| &property.name == name)
    }

    pub fn struct_def(&self, name: &Name) -> Option<&StructDef> {
        self.structs.iter().find(|def| &def.name == name)
    }

    /// Every function of the object: those of its states, then its property accessors.
    pub fn functions(&self) -> impl Iterator<Item = &Function> {
        let state_functions = self.states.iter().flat_map(|state| &state.functions);
        let accessors = self
            .properties
            .iter()
            .flat_map(|property| property.kind.accessors());
        state_functions.chain(accessors)
    }
}

impl PropertyKind {
    /// The getter and setter, whichever exist.
    pub fn accessors(&self) -> impl Iterator<Item = &Function> {
        let (getter, setter) = match self {
            PropertyKind::Accessors { getter, setter } => (getter.as_deref(), setter.as_deref()),
            PropertyKind::Auto { .. } => (None, None),
        };
        getter.into_iter().chain(setter)
    }
}

impl State {
    pub fn function(&self, name: &Name) -> Option<&Function> {
        self.functions
            .iter()
            .find(|function| &function.name == name)
    }
}

fn parse_header(reader: &mut Reader<'_>) -> Result<Header, PexError> {
    let magic_offset = reader.position();
    let magic = reader.u32("magic")?;
    if magic != MAGIC {
        return Err(PexError::new(
            magic_offset,
            PexErrorKind::BadMagic { found: magic },
        ));
    }
    let version_offset = reader.position();
    let major = reader.u8("major version")?;
    let minor = reader.u8("minor version")?;
    let game_id = reader.u16("game id")?;
    if (major, minor, game_id) != (MAJOR_VERSION, MINOR_VERSION, GAME_ID) {
        return Err(PexError::new(
            version_offset,
            PexErrorKind::UnsupportedVersion {
                major,
                minor,
                game_id,
            },
        ));
    }
    Ok(Header {
        major,
        minor,
        game_id,
        compile_time: reader.u64("compile time")?,
        source_file: reader.string("source file name")?,
        user_name: reader.string("user name")?,
        machine_name: reader.string("machine name")?,
    })
}

struct Parser<'t> {
    table: &'t StringTable,
}

impl Parser<'_> {
    fn name(&self, reader: &mut Reader<'_>, expected: &'static str) -> Result<Name, PexError> {
        self.table.name(reader, expected)
    }

    fn text(&self, reader: &mut Reader<'_>, expected: &'static str) -> Result<String, PexError> {
        self.table.text(reader, expected)
    }

    fn names(
        &self,
        reader: &mut Reader<'_>,
        expected: &'static str,
    ) -> Result<Vec<Name>, PexError> {
        reader.list(expected, |r| self.name(r, expected))
    }

    fn debug_info(&self, reader: &mut Reader<'_>) -> Result<Option<DebugInfo>, PexError> {
        if reader.u8("debug info flag")? == 0 {
            return Ok(None);
        }
        Ok(Some(DebugInfo {
            modification_time: reader.u64("debug modification time")?,
            functions: reader.list("debug function", |r| self.debug_function(r))?,
            property_groups: reader.list("property group", |r| self.property_group(r))?,
            struct_orders: reader.list("struct order", |r| self.struct_order(r))?,
        }))
    }

    fn debug_function(&self, reader: &mut Reader<'_>) -> Result<DebugFunction, PexError> {
        Ok(DebugFunction {
            object: self.name(reader, "debug object name")?,
            state: self.name(reader, "debug state name")?,
            function: self.name(reader, "debug function name")?,
            kind: reader.u8("debug function type")?,
            lines: reader.list("line number", |r| r.u16("line number"))?,
        })
    }

    fn property_group(&self, reader: &mut Reader<'_>) -> Result<PropertyGroup, PexError> {
        Ok(PropertyGroup {
            object: self.name(reader, "property group object name")?,
            name: self.name(reader, "property group name")?,
            doc: self.text(reader, "property group documentation")?,
            user_flags: reader.u32("property group user flags")?,
            properties: self.names(reader, "property group member")?,
        })
    }

    fn struct_order(&self, reader: &mut Reader<'_>) -> Result<StructOrder, PexError> {
        Ok(StructOrder {
            object: self.name(reader, "struct order object name")?,
            name: self.name(reader, "struct order name")?,
            members: self.names(reader, "struct order member")?,
        })
    }

    fn user_flag(&self, reader: &mut Reader<'_>) -> Result<UserFlag, PexError> {
        Ok(UserFlag {
            name: self.name(reader, "user flag name")?,
            bit: reader.u8("user flag bit")?,
        })
    }

    fn object(&self, reader: &mut Reader<'_>) -> Result<Object, PexError> {
        let name = self.name(reader, "object name")?;
        let size_offset = reader.position();
        let declared = reader.u32("object size")?;
        let data_start = reader.position();
        let object = Object {
            name,
            parent: self.name(reader, "parent name")?,
            doc: self.text(reader, "object documentation")?,
            is_const: reader.u8("object const flag")? != 0,
            user_flags: reader.u32("object user flags")?,
            auto_state: self.name(reader, "auto state name")?,
            structs: reader.list("struct", |r| self.struct_def(r))?,
            variables: reader.list("variable", |r| self.variable(r))?,
            properties: reader.list("property", |r| self.property(r))?,
            states: reader.list("state", |r| self.state(r))?,
        };
        let actual = reader.position() - data_start + size_of::<u32>();
        if usize::try_from(declared) != Ok(actual) {
            return Err(PexError::new(
                size_offset,
                PexErrorKind::ObjectSizeMismatch { declared, actual },
            ));
        }
        Ok(object)
    }

    fn struct_def(&self, reader: &mut Reader<'_>) -> Result<StructDef, PexError> {
        Ok(StructDef {
            name: self.name(reader, "struct name")?,
            members: reader.list("struct member", |r| self.struct_member(r))?,
        })
    }

    fn struct_member(&self, reader: &mut Reader<'_>) -> Result<StructMember, PexError> {
        Ok(StructMember {
            name: self.name(reader, "struct member name")?,
            type_name: self.name(reader, "struct member type")?,
            user_flags: reader.u32("struct member user flags")?,
            default: self.value(reader)?,
            is_const: reader.u8("struct member const flag")? != 0,
            doc: self.text(reader, "struct member documentation")?,
        })
    }

    fn variable(&self, reader: &mut Reader<'_>) -> Result<Variable, PexError> {
        Ok(Variable {
            name: self.name(reader, "variable name")?,
            type_name: self.name(reader, "variable type")?,
            user_flags: reader.u32("variable user flags")?,
            default: self.value(reader)?,
            is_const: reader.u8("variable const flag")? != 0,
        })
    }

    fn property(&self, reader: &mut Reader<'_>) -> Result<Property, PexError> {
        let name = self.name(reader, "property name")?;
        let type_name = self.name(reader, "property type")?;
        let doc = self.text(reader, "property documentation")?;
        let user_flags = reader.u32("property user flags")?;
        let flags = reader.u8("property flags")?;
        let kind = if flags & PROPERTY_AUTO != 0 {
            PropertyKind::Auto {
                variable: self.name(reader, "auto variable name")?,
            }
        } else {
            let getter = self.accessor(reader, flags & PROPERTY_READ != 0, &name)?;
            let setter = self.accessor(reader, flags & PROPERTY_WRITE != 0, &name)?;
            PropertyKind::Accessors { getter, setter }
        };
        Ok(Property {
            name,
            type_name,
            doc,
            user_flags,
            flags,
            kind,
        })
    }

    fn accessor(
        &self,
        reader: &mut Reader<'_>,
        present: bool,
        property: &Name,
    ) -> Result<Option<Box<Function>>, PexError> {
        present
            .then(|| self.function_body(reader, property.clone()).map(Box::new))
            .transpose()
    }

    fn state(&self, reader: &mut Reader<'_>) -> Result<State, PexError> {
        Ok(State {
            name: self.name(reader, "state name")?,
            functions: reader.list("function", |r| {
                let name = self.name(r, "function name")?;
                self.function_body(r, name)
            })?,
        })
    }

    fn function_body(&self, reader: &mut Reader<'_>, name: Name) -> Result<Function, PexError> {
        let return_type = self.name(reader, "return type")?;
        let doc = self.text(reader, "function documentation")?;
        let user_flags = reader.u32("function user flags")?;
        let flags = reader.u8("function flags")?;
        Ok(Function {
            name,
            return_type,
            doc,
            user_flags,
            is_global: flags & FUNCTION_GLOBAL != 0,
            is_native: flags & FUNCTION_NATIVE != 0,
            params: reader.list("parameter", |r| self.typed_name(r, "parameter"))?,
            locals: reader.list("local", |r| self.typed_name(r, "local"))?,
            instructions: reader.list("instruction", |r| self.instruction(r))?,
            lines: None,
        })
    }

    fn typed_name(
        &self,
        reader: &mut Reader<'_>,
        expected: &'static str,
    ) -> Result<TypedName, PexError> {
        Ok(TypedName {
            name: self.name(reader, expected)?,
            type_name: self.name(reader, expected)?,
        })
    }

    fn instruction(&self, reader: &mut Reader<'_>) -> Result<Instruction, PexError> {
        let offset = reader.position();
        let byte = reader.u8("opcode")?;
        let opcode = Opcode::from_byte(byte)
            .ok_or_else(|| PexError::new(offset, PexErrorKind::UnknownOpcode { opcode: byte }))?;
        let operands = (0..opcode.operand_count())
            .map(|_| self.value(reader))
            .collect::<Result<Vec<_>, _>>()?;
        let varargs = if opcode.has_varargs() {
            self.varargs(reader, opcode)?
        } else {
            Vec::new()
        };
        Ok(Instruction {
            opcode,
            operands,
            varargs,
        })
    }

    fn varargs(&self, reader: &mut Reader<'_>, opcode: Opcode) -> Result<Vec<Value>, PexError> {
        let offset = reader.position();
        let count = match self.value(reader)? {
            Value::Integer(count) => count,
            other => {
                return Err(PexError::new(
                    offset,
                    PexErrorKind::VarargCountNotInteger {
                        opcode: opcode.mnemonic(),
                        found: other.kind_name(),
                    },
                ));
            }
        };
        let count = usize::try_from(count).map_err(|_| {
            PexError::new(
                offset,
                PexErrorKind::NegativeVarargCount {
                    opcode: opcode.mnemonic(),
                    count,
                },
            )
        })?;
        let mut values = Vec::with_capacity(count.min(reader.remaining()));
        for _ in 0..count {
            values.push(self.value(reader)?);
        }
        Ok(values)
    }

    fn value(&self, reader: &mut Reader<'_>) -> Result<Value, PexError> {
        let offset = reader.position();
        Ok(match reader.u8("value tag")? {
            0 => Value::None,
            1 => Value::Identifier(self.name(reader, "identifier")?),
            2 => Value::String(self.name(reader, "string value")?.shared_text()),
            3 => Value::Integer(reader.i32("integer value")?),
            4 => Value::Float(reader.f32("float value")?),
            5 => Value::Bool(reader.u8("bool value")? != 0),
            tag => return Err(PexError::new(offset, PexErrorKind::UnknownValueTag { tag })),
        })
    }
}

/// Copies the line numbers of each debug record onto the function it describes. A record that
/// names no function of the file is left unattached.
fn attach_lines(debug: &DebugInfo, objects: &mut [Object]) {
    for record in &debug.functions {
        let Some(object) = objects
            .iter_mut()
            .find(|object| object.name == record.object)
        else {
            continue;
        };
        if let Some(function) = debug_target(object, record) {
            function.lines = Some(record.lines.clone());
        }
    }
}

/// The type values are not verified against the game: a function of a state, or the getter or
/// setter of the property the record names (accessors belong to no state).
fn debug_target<'a>(object: &'a mut Object, record: &DebugFunction) -> Option<&'a mut Function> {
    match record.kind {
        FUNCTION_KIND => object
            .states
            .iter_mut()
            .find(|state| state.name == record.state)?
            .functions
            .iter_mut()
            .find(|function| function.name == record.function),
        GETTER_KIND | SETTER_KIND => {
            let property = object
                .properties
                .iter_mut()
                .find(|property| property.name == record.function)?;
            match &mut property.kind {
                PropertyKind::Accessors { getter, .. } if record.kind == GETTER_KIND => {
                    getter.as_deref_mut()
                }
                PropertyKind::Accessors { setter, .. } => setter.as_deref_mut(),
                PropertyKind::Auto { .. } => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::papyrus::test_pex::{
        boolean, file_of, float, func, id, instruction, int, none, script, string, write,
    };

    fn n(text: &str) -> Name {
        Name::new(text)
    }

    fn parse_ok(bytes: &[u8]) -> PexFile {
        PexFile::parse(bytes).unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn the_scripts_an_object_reaches_are_its_types_and_global_call_targets_each_once() {
        use crate::papyrus::test_vm::FunctionExt;
        let builder = script("Child")
            .parent("ObjectReference")
            .variable("::q", "Quest", none())
            .variable("::k", "keyword[]", none())
            .auto_property("Kw", "Keyword[]", "::k")
            .function(
                func("OnInit")
                    .local("p", "Actor")
                    .local("pair", "Other#Pair")
                    .local("count", "Int")
                    .global_call("Game", "GetPlayer", "p", vec![])
                    .global_call("child", "Helper", "::nonevar", vec![]),
            );
        let file = parse_ok(&write(&builder.build()).bytes);

        assert_eq!(
            file.objects[0].referenced_scripts(),
            ["Quest", "keyword", "Actor", "Other", "Game"]
        );
    }

    fn parse_err(bytes: &[u8]) -> PexError {
        PexFile::parse(bytes).expect_err("the bytes must not parse")
    }

    /// A file that touches every section of the format.
    fn full_script() -> ObjectBuilderForTests {
        script("Quest")
            .parent("Form")
            .doc("A quest script")
            .constant()
            .user_flags(3)
            .auto_state("Waiting")
            .user_flag("Hidden", 0)
            .user_flag("Conditional", 1)
            .struct_def(
                "Point",
                &[("x", "Float", float(1.5)), ("label", "String", string("a"))],
            )
            .variable("count", "Int", int(-7))
            .variable("enabled", "Bool", boolean(true))
            .auto_property("Count", "Int", "count")
            .accessor_property(
                "Doubled",
                "Int",
                Some(
                    func("")
                        .returns("Int")
                        .local("t", "Int")
                        .op(Opcode::IMul, [id("t"), id("count"), int(2)])
                        .ret(id("t"))
                        .lines(&[10, 11]),
                ),
                Some(
                    func("")
                        .param("value", "Int")
                        .op(Opcode::Assign, [id("count"), id("value")])
                        .lines(&[20]),
                ),
            )
            .function(
                func("OnInit")
                    .doc("Runs first")
                    .param("a", "Int")
                    .local("b", "Int")
                    .op(Opcode::Nop, [])
                    .lines(&[5]),
            )
            .state(
                "Waiting",
                [func("Helper").global().returns("Int").ret(int(1))],
            )
            .state("", [func("Native").native()])
            .property_group(PropertyGroup {
                object: n("Quest"),
                name: n("Group"),
                doc: "docs".to_owned(),
                user_flags: 9,
                properties: vec![n("Count"), n("Doubled")],
            })
            .struct_order(StructOrder {
                object: n("Quest"),
                name: n("Point"),
                members: vec![n("x"), n("label")],
            })
    }

    type ObjectBuilderForTests = crate::papyrus::test_pex::ObjectBuilder;

    #[test]
    fn a_minimal_file_written_by_hand_parses() {
        let mut bytes = Vec::new();
        bytes.extend(0xFA57_C0DE_u32.to_le_bytes());
        bytes.extend([3, 9, 2, 0]);
        bytes.extend(0_u64.to_le_bytes());
        bytes.extend([0; 6]);
        bytes.extend(2_u16.to_le_bytes());
        bytes.extend([3, 0, b'F', b'o', b'o', 0, 0]);
        bytes.push(0);
        bytes.extend(0_u16.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(0_u16.to_le_bytes());
        bytes.extend(23_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.push(0);
        bytes.extend(0_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend([0; 8]);

        let file = parse_ok(&bytes);

        assert_eq!(file.objects.len(), 1);
        assert_eq!(file.objects[0].name.as_str(), "Foo");
        assert!(file.objects[0].parent.is_empty());
        assert!(file.debug.is_none());
    }

    #[test]
    fn every_section_survives_a_round_trip() {
        let expected = full_script().build();
        assert_eq!(parse_ok(&write(&expected).bytes), expected);
    }

    #[test]
    fn the_header_fields_are_read() {
        let file = parse_ok(&script("A").bytes());
        assert_eq!(
            file.header,
            Header {
                major: 3,
                minor: 9,
                game_id: 2,
                compile_time: 1_700_000_000,
                source_file: "Source.psc".to_owned(),
                user_name: "user".to_owned(),
                machine_name: "machine".to_owned(),
            }
        );
    }

    #[test]
    fn several_objects_are_read_in_order() {
        let expected = file_of([script("First"), script("Second").parent("First")]);
        let file = parse_ok(&write(&expected).bytes);
        assert_eq!(file, expected);
        assert_eq!(file.object(&n("SECOND")).unwrap().parent, n("first"));
    }

    #[test]
    fn a_file_without_objects_parses() {
        assert_eq!(parse_ok(&write(&file_of([])).bytes).objects.len(), 0);
    }

    #[test]
    fn every_opcode_round_trips_with_its_operand_count() {
        for opcode in Opcode::all() {
            let operands = (0..opcode.operand_count()).map(|i| id(&format!("v{i}")));
            let varargs = if opcode.has_varargs() {
                vec![int(1), string("s")]
            } else {
                Vec::new()
            };
            let expected = instruction(opcode, operands, varargs);
            let bytes = script("S")
                .function(func("F").call(
                    expected.opcode,
                    expected.operands.clone(),
                    expected.varargs.clone(),
                ))
                .bytes();

            let file = parse_ok(&bytes);

            let parsed = &file.functions().next().unwrap().instructions;
            assert_eq!(parsed, &[expected], "{opcode}");
        }
    }

    #[test]
    fn calls_carry_zero_or_many_varargs() {
        for varargs in [
            vec![],
            vec![none()],
            vec![int(1), id("x"), float(2.0), boolean(false)],
        ] {
            let bytes = script("S")
                .function(func("F").call(
                    Opcode::CallStatic,
                    [id("T"), id("f"), id("d")],
                    varargs.clone(),
                ))
                .bytes();
            let file = parse_ok(&bytes);
            let call = &file.functions().next().unwrap().instructions[0];
            assert_eq!(call.varargs, varargs);
            assert_eq!(call.operands, [id("T"), id("f"), id("d")]);
        }
    }

    #[test]
    fn every_value_tag_round_trips() {
        let values = [
            none(),
            id("Name"),
            string("Case Sensitive"),
            string(""),
            int(i32::MIN),
            int(i32::MAX),
            float(-0.5),
            boolean(true),
            boolean(false),
        ];
        let mut builder = script("S");
        for (index, value) in values.iter().enumerate() {
            builder = builder.variable(&format!("v{index}"), "Var", value.clone());
        }

        let file = parse_ok(&builder.bytes());

        let parsed: Vec<_> = file.objects[0]
            .variables
            .iter()
            .map(|variable| variable.default.clone())
            .collect();
        assert_eq!(parsed, values);
    }

    #[test]
    fn a_nonzero_bool_byte_is_true() {
        let mut bytes = script("S").variable("v", "Bool", boolean(false)).bytes();
        // The bool byte is followed by the const flag, the property count and the state count.
        let bool_byte = bytes.len() - 6;
        bytes[bool_byte] = 7;
        let file = parse_ok(&bytes);
        assert_eq!(file.objects[0].variables[0].default, Value::Bool(true));
    }

    #[test]
    fn string_values_stay_case_sensitive_while_identifiers_do_not() {
        let file = parse_ok(
            &script("S")
                .variable("a", "String", string("Hello"))
                .variable("b", "Var", id("Hello"))
                .bytes(),
        );
        let [a, b] = &file.objects[0].variables[..] else {
            panic!("two variables expected");
        };
        assert_ne!(a.default, Value::String("hello".into()));
        assert_eq!(b.default, id("HELLO"));
    }

    #[test]
    fn lookups_ignore_ascii_case() {
        let file = parse_ok(&full_script().bytes());
        let object = file.object(&n("QUEST")).unwrap();
        assert!(object.variable(&n("COUNT")).is_some());
        assert!(object.property(&n("doubled")).is_some());
        assert!(object.struct_def(&n("POINT")).is_some());
        assert!(
            object
                .state(&n("waiting"))
                .unwrap()
                .function(&n("HELPER"))
                .is_some()
        );
    }

    #[test]
    fn the_default_state_has_an_empty_name() {
        let file = parse_ok(&full_script().bytes());
        let default = file.objects[0].state(&n("")).unwrap();
        assert!(default.function(&n("onint")).is_none());
        assert!(default.function(&n("oninit")).is_some());
    }

    #[test]
    fn function_flags_and_property_flags_are_decoded() {
        let file = parse_ok(&full_script().bytes());
        let object = &file.objects[0];
        let helper = object
            .state(&n("Waiting"))
            .unwrap()
            .function(&n("Helper"))
            .unwrap();
        let native = object
            .state(&n(""))
            .unwrap()
            .function(&n("Native"))
            .unwrap();
        assert!(helper.is_global && !helper.is_native);
        assert!(native.is_native && !native.is_global);
        let auto = object.property(&n("Count")).unwrap();
        assert!(auto.is_readable() && auto.is_writable());
        assert_eq!(
            auto.kind,
            PropertyKind::Auto {
                variable: n("count")
            }
        );
    }

    #[test]
    fn a_read_only_property_has_a_getter_and_no_setter() {
        let file = parse_ok(
            &script("S")
                .accessor_property("P", "Int", Some(func("").returns("Int").ret(int(1))), None)
                .bytes(),
        );
        let property = &file.objects[0].properties[0];
        let PropertyKind::Accessors { getter, setter } = &property.kind else {
            panic!("accessors expected");
        };
        assert!(property.is_readable() && !property.is_writable());
        assert_eq!(getter.as_ref().unwrap().name, n("P"));
        assert!(setter.is_none());
    }

    #[test]
    fn functions_lists_state_functions_and_accessors() {
        let file = parse_ok(&full_script().bytes());
        let mut names: Vec<_> = file
            .functions()
            .map(|f| f.name.as_str().to_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["Doubled", "Doubled", "Helper", "Native", "OnInit"]);
    }

    #[test]
    fn debug_lines_attach_to_functions_getters_and_setters() {
        let file = parse_ok(&full_script().bytes());
        let object = &file.objects[0];
        let on_init = object
            .state(&n(""))
            .unwrap()
            .function(&n("OnInit"))
            .unwrap();
        assert_eq!(on_init.lines.as_deref(), Some(&[5][..]));
        let PropertyKind::Accessors { getter, setter } =
            &object.property(&n("Doubled")).unwrap().kind
        else {
            panic!("accessors expected");
        };
        assert_eq!(
            getter.as_ref().unwrap().lines.as_deref(),
            Some(&[10, 11][..])
        );
        assert_eq!(setter.as_ref().unwrap().lines.as_deref(), Some(&[20][..]));
        let helper = object
            .state(&n("Waiting"))
            .unwrap()
            .function(&n("Helper"))
            .unwrap();
        assert_eq!(helper.lines, None);
    }

    #[test]
    fn the_raw_debug_section_is_kept() {
        let file = parse_ok(&full_script().bytes());
        let debug = file.debug.unwrap();
        assert_eq!(debug.modification_time, 0x0123_4567_89AB_CDEF);
        assert_eq!(debug.functions.len(), 3);
        assert_eq!(debug.property_groups.len(), 1);
        assert_eq!(
            debug.property_groups[0].properties,
            [n("Count"), n("Doubled")]
        );
        assert_eq!(debug.struct_orders[0].members, [n("x"), n("label")]);
    }

    #[test]
    fn a_debug_record_naming_no_function_attaches_nowhere() {
        let mut file = script("S")
            .function(func("F").op(Opcode::Nop, []).lines(&[1]))
            .build();
        let stray = |function: &str, kind: u8| DebugFunction {
            object: n("S"),
            state: n(""),
            function: n(function),
            kind,
            lines: vec![9],
        };
        let debug = file.debug.as_mut().unwrap();
        debug.functions = vec![stray("Missing", 0), stray("F", 7), stray("F", 1)];
        let reparsed = parse_ok(&write(&file).bytes);
        assert_eq!(reparsed.functions().next().unwrap().lines, None);
    }

    #[test]
    fn a_file_without_debug_info_has_no_lines() {
        let file = parse_ok(&script("S").function(func("F")).bytes());
        assert!(file.debug.is_none());
        assert_eq!(file.functions().next().unwrap().lines, None);
    }

    #[test]
    fn an_empty_debug_section_is_kept_as_present() {
        let file = parse_ok(&script("S").with_debug().bytes());
        assert_eq!(file.debug.unwrap().functions, []);
    }

    #[test]
    fn an_empty_input_is_truncated_at_offset_zero() {
        assert_eq!(
            parse_err(&[]),
            PexError {
                offset: 0,
                kind: PexErrorKind::Truncated { expected: "magic" }
            }
        );
    }

    #[test]
    fn a_wrong_magic_is_rejected() {
        let mut bytes = script("S").bytes();
        bytes[0] ^= 0xFF;
        let error = parse_err(&bytes);
        assert_eq!(error.offset, 0);
        assert!(matches!(error.kind, PexErrorKind::BadMagic { found } if found != MAGIC));
    }

    #[test]
    fn another_version_or_game_is_rejected_with_the_values_found() {
        for (major, minor, game_id) in [(3, 8, 2), (4, 9, 2), (3, 9, 1), (3, 9, 0x1234)] {
            let mut file = script("S").build();
            file.header.major = major;
            file.header.minor = minor;
            file.header.game_id = game_id;
            let error = parse_err(&write(&file).bytes);
            assert_eq!(
                error,
                PexError {
                    offset: 4,
                    kind: PexErrorKind::UnsupportedVersion {
                        major,
                        minor,
                        game_id
                    }
                }
            );
        }
    }

    #[test]
    fn every_proper_prefix_of_a_valid_file_is_an_error() {
        let bytes = full_script().bytes();
        for length in 0..bytes.len() {
            let error = PexFile::parse(&bytes[..length]).expect_err(&format!("prefix {length}"));
            assert!(error.offset <= length, "prefix {length}: {error}");
        }
        assert!(PexFile::parse(&bytes).is_ok());
    }

    #[test]
    fn bytes_after_the_last_object_are_rejected() {
        let mut bytes = script("S").bytes();
        let end = bytes.len();
        bytes.extend([1, 2, 3]);
        assert_eq!(
            parse_err(&bytes),
            PexError {
                offset: end,
                kind: PexErrorKind::TrailingBytes { count: 3 }
            }
        );
    }

    #[test]
    fn a_string_index_past_the_table_is_rejected() {
        let mut bytes = script("S").function(func("F").ret(id("x"))).bytes();
        let end = bytes.len();
        bytes[end - 2..].copy_from_slice(&0xFFFF_u16.to_le_bytes());
        let error = parse_err(&bytes);
        assert_eq!(error.offset, end - 2);
        assert!(matches!(
            error.kind,
            PexErrorKind::StringIndexOutOfRange { index: 0xFFFF, count } if count < 20
        ));
    }

    #[test]
    fn opcode_47_is_rejected() {
        let mut bytes = script("S").function(func("F").op(Opcode::Nop, [])).bytes();
        let last = bytes.len() - 1;
        bytes[last] = 47;
        assert_eq!(
            parse_err(&bytes),
            PexError {
                offset: last,
                kind: PexErrorKind::UnknownOpcode { opcode: 47 }
            }
        );
    }

    #[test]
    fn value_tag_6_is_rejected() {
        let mut bytes = script("S").function(func("F").ret(none())).bytes();
        let last = bytes.len() - 1;
        bytes[last] = 6;
        assert_eq!(
            parse_err(&bytes),
            PexError {
                offset: last,
                kind: PexErrorKind::UnknownValueTag { tag: 6 }
            }
        );
    }

    #[test]
    fn an_object_size_that_is_too_large_or_too_small_is_rejected() {
        let written = write(&script("S").function(func("F")).build());
        let at = written.object_size_offsets[0];
        let declared = u32::from_le_bytes(written.bytes[at..at + 4].try_into().unwrap());
        for wrong in [declared + 1, declared - 1, 0] {
            let mut bytes = written.bytes.clone();
            bytes[at..at + 4].copy_from_slice(&wrong.to_le_bytes());
            assert_eq!(
                parse_err(&bytes),
                PexError {
                    offset: at,
                    kind: PexErrorKind::ObjectSizeMismatch {
                        declared: wrong,
                        actual: declared as usize
                    }
                }
            );
        }
    }

    #[test]
    fn a_vararg_count_that_is_not_an_integer_is_rejected() {
        let mut bytes = script("S")
            .function(func("F").call(Opcode::CallParent, [id("f"), id("d")], []))
            .bytes();
        let tag = bytes.len() - 5;
        bytes[tag] = 0;
        assert_eq!(
            parse_err(&bytes),
            PexError {
                offset: tag,
                kind: PexErrorKind::VarargCountNotInteger {
                    opcode: "callparent",
                    found: "none"
                }
            }
        );
    }

    #[test]
    fn a_negative_vararg_count_is_rejected() {
        let mut bytes = script("S")
            .function(func("F").call(Opcode::CallParent, [id("f"), id("d")], []))
            .bytes();
        let end = bytes.len();
        bytes[end - 4..].copy_from_slice(&(-1_i32).to_le_bytes());
        assert_eq!(
            parse_err(&bytes),
            PexError {
                offset: end - 5,
                kind: PexErrorKind::NegativeVarargCount {
                    opcode: "callparent",
                    count: -1
                }
            }
        );
    }

    #[test]
    fn a_huge_vararg_count_fails_without_allocating_it() {
        let mut bytes = script("S")
            .function(func("F").call(Opcode::CallParent, [id("f"), id("d")], []))
            .bytes();
        let end = bytes.len();
        bytes[end - 4..].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(matches!(
            parse_err(&bytes).kind,
            PexErrorKind::Truncated { .. }
        ));
    }

    #[test]
    fn text_that_is_not_utf8_is_rejected() {
        let mut bytes = script("S").bytes();
        bytes[18] = 0xFF;
        assert_eq!(
            parse_err(&bytes),
            PexError {
                offset: 18,
                kind: PexErrorKind::InvalidUtf8 {
                    expected: "source file name"
                }
            }
        );
    }

    #[test]
    fn errors_name_the_offset_and_what_was_expected() {
        let message = parse_err(&[0xDE, 0xC0]).to_string();
        assert_eq!(
            message,
            "at offset 0: unexpected end of data while reading magic"
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn arbitrary_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..600)) {
            let _ = PexFile::parse(&bytes);
        }

        #[test]
        fn a_valid_header_followed_by_arbitrary_bytes_never_panics(
            tail in prop::collection::vec(any::<u8>(), 0..600),
        ) {
            let valid = script("S").bytes();
            let mut bytes = valid[..16].to_vec();
            bytes.extend(tail);
            let _ = PexFile::parse(&bytes);
        }

        #[test]
        fn mutated_valid_files_never_panic(
            edits in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
            cut in prop::option::of(any::<prop::sample::Index>()),
        ) {
            let mut bytes = full_script().bytes();
            for (index, value) in edits {
                let at = index.index(bytes.len());
                bytes[at] = value;
            }
            if let Some(cut) = cut {
                bytes.truncate(cut.index(bytes.len() + 1));
            }
            let _ = PexFile::parse(&bytes);
        }
    }
}
