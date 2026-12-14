//! Turns a parsed script object into a [`ScriptClass`] on top of its already linked parent.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::class::{
    FunctionDef, PropertyDef, ScriptClass, StructMemberDef, StructType, VariableDef,
};
use super::code::{Arith, Comparison, Dest, Instr, Operand, Place, Search};
use super::name::Name;
use super::opcode::Opcode;
use super::pex;
use super::types::{StructName, TypeRef};
use super::value::{self, Value};

const SELF: &str = "self";
const NONE_VAR: &str = "::nonevar";
/// The implicit variable `ScriptObject.GotoState` and `GetState` work on.
const STATE: &str = "::State";

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LinkError {
    #[error("{function}, instruction {instruction} ({opcode}): {problem}")]
    Instruction {
        function: Name,
        instruction: usize,
        opcode: Opcode,
        problem: InstructionProblem,
    },
    #[error("property {property} is backed by the missing variable {variable}")]
    MissingAutoVariable { property: Name, variable: Name },
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum InstructionProblem {
    #[error("the jump target {target} is outside the function of {length} instructions")]
    JumpOutOfRange { target: i64, length: usize },
    #[error("the jump offset is a {found} value, expected an integer")]
    JumpOffsetNotInteger { found: &'static str },
    #[error("operand {index} is a {found} value, expected a name")]
    ExpectedName { index: usize, found: &'static str },
    #[error("operand {index} is a {found} value, expected a variable to write")]
    ExpectedVariable { index: usize, found: &'static str },
}

pub(crate) fn link(
    object: &pex::Object,
    parent: Option<Rc<ScriptClass>>,
) -> Result<ScriptClass, LinkError> {
    let own_structs: HashSet<Name> = object.structs.iter().map(|s| s.name.clone()).collect();
    let types = TypeParser {
        script: object.name.clone(),
        own_structs,
    };
    let structs = object
        .structs
        .iter()
        .map(|def| (def.name.clone(), Rc::new(types.struct_type(def))))
        .collect();

    let mut variables: Vec<VariableDef> = parent.as_deref().map_or_else(Vec::new, |p| {
        p.variables
            .iter()
            .map(|v| VariableDef {
                name: v.name.clone(),
                ty: v.ty.clone(),
                initial: v.initial.clone(),
            })
            .collect()
    });
    // The compiler reads and writes a parent's auto property variable (`::Name_var`) directly
    // from child scripts, so names resolve through the whole chain.
    let mut members = parent
        .as_deref()
        .map_or_else(HashMap::new, |p| p.members.clone());
    for variable in &object.variables {
        let ty = types.parse(&variable.type_name);
        members.insert(variable.name.clone(), variables.len());
        variables.push(VariableDef {
            name: variable.name.clone(),
            initial: constant(&variable.default, &ty),
            ty,
        });
    }

    let scope = ClassScope {
        types: &types,
        members: &members,
        variables: &variables,
        parent: parent.clone(),
    };

    let mut properties = parent
        .as_deref()
        .map_or_else(HashMap::new, |p| p.properties.clone());
    for property in &object.properties {
        properties.insert(property.name.clone(), Rc::new(scope.property(property)?));
    }

    let mut default_functions = parent
        .as_deref()
        .map_or_else(HashMap::new, |p| p.default_functions.clone());
    let mut state_functions = parent
        .as_deref()
        .map_or_else(HashMap::new, |p| p.state_functions.clone());
    for state in &object.states {
        for function in &state.functions {
            let linked = Rc::new(scope.function(function, &state.name)?);
            let table = if state.name.is_empty() {
                &mut default_functions
            } else {
                state_functions.entry(state.name.clone()).or_default()
            };
            table.insert(function.name.clone(), linked);
        }
    }

    let auto_state = match (&object.auto_state, parent.as_deref()) {
        (own, Some(parent)) if own.is_empty() => parent.auto_state.clone(),
        (own, _) => own.clone(),
    };

    Ok(ScriptClass {
        name: object.name.clone(),
        parent,
        auto_state,
        variables,
        members,
        properties,
        structs,
        default_functions,
        state_functions,
    })
}

/// A stored default as a value of its declared type. Defaults are literals, never objects.
fn constant(stored: &pex::Value, ty: &TypeRef) -> Value {
    let literal = match stored {
        pex::Value::None | pex::Value::Identifier(_) => Value::None,
        pex::Value::String(text) => Value::Str(Rc::clone(text)),
        pex::Value::Integer(number) => Value::Int(*number),
        pex::Value::Float(number) => Value::Float(*number),
        pex::Value::Bool(flag) => Value::Bool(*flag),
    };
    value::coerce_literal(literal, ty)
}

struct TypeParser {
    script: Name,
    own_structs: HashSet<Name>,
}

impl TypeParser {
    fn parse(&self, name: &Name) -> TypeRef {
        TypeRef::parse(name.as_str(), &self.script, &|candidate| {
            self.own_structs.contains(candidate)
        })
    }

    fn struct_type(&self, def: &pex::StructDef) -> StructType {
        StructType {
            name: StructName {
                script: self.script.clone(),
                name: def.name.clone(),
            },
            members: def
                .members
                .iter()
                .map(|member| {
                    let ty = self.parse(&member.type_name);
                    StructMemberDef {
                        name: member.name.clone(),
                        default: constant(&member.default, &ty),
                        ty,
                    }
                })
                .collect(),
        }
    }
}

struct ClassScope<'a> {
    types: &'a TypeParser,
    members: &'a HashMap<Name, usize>,
    variables: &'a [VariableDef],
    parent: Option<Rc<ScriptClass>>,
}

impl ClassScope<'_> {
    fn property(&self, property: &pex::Property) -> Result<PropertyDef, LinkError> {
        let ty = self.types.parse(&property.type_name);
        match &property.kind {
            pex::PropertyKind::Auto { variable } => {
                let slot =
                    *self
                        .members
                        .get(variable)
                        .ok_or_else(|| LinkError::MissingAutoVariable {
                            property: property.name.clone(),
                            variable: variable.clone(),
                        })?;
                let place = Dest {
                    place: Place::Member(slot),
                    ty: ty.clone(),
                };
                let getter = self.accessor(
                    &property.name,
                    Vec::new(),
                    ty.clone(),
                    vec![Instr::Return {
                        value: Operand::Member(slot),
                    }],
                );
                let setter = self.accessor(
                    &property.name,
                    vec![ty.clone()],
                    TypeRef::None,
                    vec![Instr::Assign {
                        dest: place,
                        src: Operand::Local(0),
                    }],
                );
                Ok(PropertyDef {
                    ty,
                    backing: Some(slot),
                    getter: property.is_readable().then(|| Rc::new(getter)),
                    setter: property.is_writable().then(|| Rc::new(setter)),
                })
            }
            pex::PropertyKind::Accessors { getter, setter } => {
                let accessor = |function: &Option<Box<pex::Function>>| {
                    function
                        .as_deref()
                        .map(|function| self.function(function, &Name::new("")).map(Rc::new))
                        .transpose()
                };
                Ok(PropertyDef {
                    ty,
                    backing: None,
                    getter: accessor(getter)?,
                    setter: accessor(setter)?,
                })
            }
        }
    }

    /// A generated accessor of an auto property.
    fn accessor(
        &self,
        property: &Name,
        params: Vec<TypeRef>,
        return_type: TypeRef,
        code: Vec<Instr>,
    ) -> FunctionDef {
        FunctionDef {
            name: property.clone(),
            script: self.types.script.clone(),
            state: Name::new(""),
            is_native: false,
            local_types: params.clone(),
            params,
            return_type,
            code,
            lines: None,
            parent: self.parent.clone(),
        }
    }

    fn function(&self, function: &pex::Function, state: &Name) -> Result<FunctionDef, LinkError> {
        let slots = function.params.iter().chain(&function.locals);
        let local_types: Vec<TypeRef> = slots
            .clone()
            .map(|slot| self.types.parse(&slot.type_name))
            .collect();
        let mut locals = HashMap::new();
        for (index, slot) in slots.enumerate() {
            locals.entry(slot.name.clone()).or_insert(index);
        }
        let scope = FunctionScope {
            class: self,
            locals,
            local_types: &local_types,
            length: function.instructions.len(),
        };
        let code = function
            .instructions
            .iter()
            .enumerate()
            .map(|(index, instruction)| {
                scope
                    .instruction(index, instruction)
                    .map_err(|problem| LinkError::Instruction {
                        function: function.name.clone(),
                        instruction: index,
                        opcode: instruction.opcode,
                        problem,
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(FunctionDef {
            name: function.name.clone(),
            script: self.types.script.clone(),
            state: state.clone(),
            is_native: function.is_native,
            params: local_types[..function.params.len()].to_vec(),
            return_type: self.types.parse(&function.return_type),
            local_types,
            code,
            lines: function.lines.clone(),
            parent: self.parent.clone(),
        })
    }
}

struct FunctionScope<'a> {
    class: &'a ClassScope<'a>,
    locals: HashMap<Name, usize>,
    local_types: &'a [TypeRef],
    length: usize,
}

impl FunctionScope<'_> {
    fn operand(&self, value: &pex::Value) -> Operand {
        match value {
            pex::Value::Identifier(name) => {
                if name.as_str().eq_ignore_ascii_case(SELF) {
                    Operand::SelfRef
                } else if name.as_str().eq_ignore_ascii_case(STATE) {
                    Operand::State
                } else if name.as_str().eq_ignore_ascii_case(NONE_VAR) {
                    Operand::Const(Value::None)
                } else if let Some(&index) = self.locals.get(name) {
                    Operand::Local(index)
                } else if let Some(&slot) = self.class.members.get(name) {
                    Operand::Member(slot)
                } else {
                    Operand::Unresolved(name.clone())
                }
            }
            pex::Value::None => Operand::Const(Value::None),
            pex::Value::String(text) => Operand::Const(Value::Str(Rc::clone(text))),
            pex::Value::Integer(number) => Operand::Const(Value::Int(*number)),
            pex::Value::Float(number) => Operand::Const(Value::Float(*number)),
            pex::Value::Bool(flag) => Operand::Const(Value::Bool(*flag)),
        }
    }

    fn dest(&self, operands: &[pex::Value], index: usize) -> Result<Dest, InstructionProblem> {
        let pex::Value::Identifier(name) = &operands[index] else {
            return Err(InstructionProblem::ExpectedVariable {
                index,
                found: operands[index].kind_name(),
            });
        };
        let (place, ty) = if name.as_str().eq_ignore_ascii_case(NONE_VAR) {
            (Place::Discard, TypeRef::None)
        } else if name.as_str().eq_ignore_ascii_case(STATE) {
            (Place::State, TypeRef::String)
        } else if let Some(&index) = self.locals.get(name) {
            (Place::Local(index), self.local_types[index].clone())
        } else if let Some(&slot) = self.class.members.get(name) {
            (Place::Member(slot), self.class.variables[slot].ty.clone())
        } else {
            (Place::Unresolved(name.clone()), TypeRef::None)
        };
        Ok(Dest { place, ty })
    }

    fn jump_target(&self, here: usize, offset: &pex::Value) -> Result<usize, InstructionProblem> {
        let pex::Value::Integer(offset) = offset else {
            return Err(InstructionProblem::JumpOffsetNotInteger {
                found: offset.kind_name(),
            });
        };
        let target = here as i64 + i64::from(*offset);
        usize::try_from(target)
            .ok()
            .filter(|&target| target <= self.length)
            .ok_or(InstructionProblem::JumpOutOfRange {
                target,
                length: self.length,
            })
    }

    fn instruction(
        &self,
        here: usize,
        instruction: &pex::Instruction,
    ) -> Result<Instr, InstructionProblem> {
        let ops = &instruction.operands;
        let operand = |index: usize| self.operand(&ops[index]);
        let dest = |index: usize| self.dest(ops, index);
        let name = |index: usize| name_operand(ops, index);
        let args = || {
            instruction
                .varargs
                .iter()
                .map(|v| self.operand(v))
                .collect()
        };
        let arith = |op| -> Result<Instr, InstructionProblem> {
            Ok(Instr::Arith {
                op,
                dest: dest(0)?,
                a: operand(1),
                b: operand(2),
            })
        };
        let compare = |op| -> Result<Instr, InstructionProblem> {
            Ok(Instr::Compare {
                op,
                dest: dest(0)?,
                a: operand(1),
                b: operand(2),
            })
        };
        Ok(match instruction.opcode {
            Opcode::Nop => Instr::Nop,
            Opcode::IAdd => arith(Arith::IAdd)?,
            Opcode::FAdd => arith(Arith::FAdd)?,
            Opcode::ISub => arith(Arith::ISub)?,
            Opcode::FSub => arith(Arith::FSub)?,
            Opcode::IMul => arith(Arith::IMul)?,
            Opcode::FMul => arith(Arith::FMul)?,
            Opcode::IDiv => arith(Arith::IDiv)?,
            Opcode::FDiv => arith(Arith::FDiv)?,
            Opcode::IMod => arith(Arith::IMod)?,
            Opcode::Not => Instr::Not {
                dest: dest(0)?,
                src: operand(1),
            },
            Opcode::INeg => Instr::INeg {
                dest: dest(0)?,
                src: operand(1),
            },
            Opcode::FNeg => Instr::FNeg {
                dest: dest(0)?,
                src: operand(1),
            },
            Opcode::Assign => Instr::Assign {
                dest: dest(0)?,
                src: operand(1),
            },
            Opcode::Cast => Instr::Cast {
                dest: dest(0)?,
                src: operand(1),
            },
            Opcode::CmpEq => compare(Comparison::Eq)?,
            Opcode::CmpLt => compare(Comparison::Lt)?,
            Opcode::CmpLte => compare(Comparison::Lte)?,
            Opcode::CmpGt => compare(Comparison::Gt)?,
            Opcode::CmpGte => compare(Comparison::Gte)?,
            Opcode::Jmp => Instr::Jump {
                target: self.jump_target(here, &ops[0])?,
            },
            Opcode::JmpT | Opcode::JmpF => Instr::JumpIf {
                condition: operand(0),
                when: instruction.opcode == Opcode::JmpT,
                target: self.jump_target(here, &ops[1])?,
            },
            Opcode::CallMethod => Instr::CallMethod {
                function: name(0)?,
                object: operand(1),
                dest: dest(2)?,
                args: args(),
            },
            Opcode::CallParent => Instr::CallParent {
                function: name(0)?,
                dest: dest(1)?,
                args: args(),
            },
            Opcode::CallStatic => Instr::CallStatic {
                script: name(0)?,
                function: name(1)?,
                dest: dest(2)?,
                args: args(),
            },
            Opcode::Return => Instr::Return { value: operand(0) },
            Opcode::StrCat => Instr::StrCat {
                dest: dest(0)?,
                a: operand(1),
                b: operand(2),
            },
            Opcode::PropGet => Instr::PropGet {
                property: name(0)?,
                object: operand(1),
                dest: dest(2)?,
            },
            Opcode::PropSet => Instr::PropSet {
                property: name(0)?,
                object: operand(1),
                value: operand(2),
            },
            Opcode::ArrayCreate => Instr::ArrayCreate {
                dest: dest(0)?,
                length: operand(1),
            },
            Opcode::ArrayLength => Instr::ArrayLength {
                dest: dest(0)?,
                array: operand(1),
            },
            Opcode::ArrayGetElement => Instr::ArrayGet {
                dest: dest(0)?,
                array: operand(1),
                index: operand(2),
            },
            Opcode::ArraySetElement => Instr::ArraySet {
                array: operand(0),
                index: operand(1),
                value: operand(2),
            },
            Opcode::ArrayFindElement | Opcode::ArrayRFindElement => Instr::ArrayFind {
                search: search(instruction.opcode == Opcode::ArrayRFindElement),
                array: operand(0),
                dest: dest(1)?,
                element: operand(2),
                start: operand(3),
            },
            Opcode::Is => Instr::Is {
                dest: dest(0)?,
                src: operand(1),
                target: self.class.types.parse(&name(2)?),
            },
            Opcode::StructCreate => Instr::StructCreate { dest: dest(0)? },
            Opcode::StructGet => Instr::StructGet {
                dest: dest(0)?,
                structure: operand(1),
                member: name(2)?,
            },
            Opcode::StructSet => Instr::StructSet {
                structure: operand(0),
                member: name(1)?,
                value: operand(2),
            },
            Opcode::ArrayFindStruct | Opcode::ArrayRFindStruct => Instr::ArrayFindStruct {
                search: search(instruction.opcode == Opcode::ArrayRFindStruct),
                array: operand(0),
                dest: dest(1)?,
                member: name(2)?,
                value: operand(3),
                start: operand(4),
            },
            Opcode::ArrayAdd => Instr::ArrayAdd {
                array: operand(0),
                element: operand(1),
                count: operand(2),
            },
            Opcode::ArrayInsert => Instr::ArrayInsert {
                array: operand(0),
                element: operand(1),
                index: operand(2),
            },
            Opcode::ArrayRemoveLast => Instr::ArrayRemoveLast { array: operand(0) },
            Opcode::ArrayRemove => Instr::ArrayRemove {
                array: operand(0),
                index: operand(1),
                count: operand(2),
            },
            Opcode::ArrayClear => Instr::ArrayClear { array: operand(0) },
        })
    }
}

fn search(reverse: bool) -> Search {
    if reverse {
        Search::Reverse
    } else {
        Search::Forward
    }
}

fn name_operand(operands: &[pex::Value], index: usize) -> Result<Name, InstructionProblem> {
    match &operands[index] {
        pex::Value::Identifier(name) => Ok(name.clone()),
        pex::Value::String(text) => Ok(Name::new(text)),
        other => Err(InstructionProblem::ExpectedName {
            index,
            found: other.kind_name(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::papyrus::test_pex::{float, func, id, int, none, script, string};

    fn n(text: &str) -> Name {
        Name::new(text)
    }

    fn link_one(
        builder: crate::papyrus::test_pex::ObjectBuilder,
    ) -> Result<ScriptClass, LinkError> {
        link(&builder.build().objects[0], None)
    }

    fn linked(builder: crate::papyrus::test_pex::ObjectBuilder) -> ScriptClass {
        link_one(builder).unwrap_or_else(|error| panic!("{error}"))
    }

    fn code(class: &ScriptClass, function: &str) -> Vec<Instr> {
        class.default_functions[&n(function)].code.clone()
    }

    #[test]
    fn operands_resolve_to_locals_members_self_and_constants() {
        let class = linked(
            script("S").variable("count", "Int", int(0)).function(
                func("F")
                    .param("p", "Float")
                    .local("t", "Int")
                    .op(Opcode::IAdd, [id("t"), id("COUNT"), id("p")])
                    .op(Opcode::Assign, [id("::NoneVar"), id("self")])
                    .op(Opcode::Assign, [id("t"), string("text")])
                    .op(Opcode::Assign, [id("t"), id("ghost")]),
            ),
        );
        let local = |index| Dest {
            place: Place::Local(index),
            ty: TypeRef::Int,
        };
        assert_eq!(
            code(&class, "F"),
            [
                Instr::Arith {
                    op: Arith::IAdd,
                    dest: local(1),
                    a: Operand::Member(0),
                    b: Operand::Local(0),
                },
                Instr::Assign {
                    dest: Dest {
                        place: Place::Discard,
                        ty: TypeRef::None
                    },
                    src: Operand::SelfRef,
                },
                Instr::Assign {
                    dest: local(1),
                    src: Operand::Const(Value::string("text")),
                },
                Instr::Assign {
                    dest: local(1),
                    src: Operand::Unresolved(n("ghost")),
                },
            ]
        );
    }

    #[test]
    fn the_implicit_state_variable_links_as_the_instance_state() {
        let class = linked(
            script("S").function(
                func("F")
                    .local("old", "String")
                    .op(Opcode::Assign, [id("old"), id("::state")])
                    .op(Opcode::Assign, [id("::State"), id("old")]),
            ),
        );
        let [Instr::Assign { src, .. }, Instr::Assign { dest, .. }] = &code(&class, "F")[..] else {
            panic!("two assigns expected");
        };
        assert_eq!(src, &Operand::State);
        assert_eq!(
            dest,
            &Dest {
                place: Place::State,
                ty: TypeRef::String
            }
        );
    }

    #[test]
    fn member_slots_continue_after_the_parent_variables() {
        let parent = Rc::new(linked(
            script("Parent")
                .variable("a", "Int", int(1))
                .variable("b", "Int", int(2)),
        ));
        let child = link(
            &script("Child")
                .parent("Parent")
                .variable("c", "Float", int(3))
                .function(func("F").op(Opcode::Assign, [id("c"), float(1.0)]))
                .build()
                .objects[0],
            Some(parent),
        )
        .unwrap();
        assert_eq!(child.variables.len(), 3);
        assert_eq!(child.variables[2].initial, Value::Float(3.0));
        let Instr::Assign { dest, .. } = &code(&child, "F")[0] else {
            panic!("assign expected");
        };
        assert_eq!(dest.place, Place::Member(2));
        assert_eq!(dest.ty, TypeRef::Float);
    }

    #[test]
    fn a_child_resolves_inherited_variables_and_its_own_hide_the_parents() {
        let parent = Rc::new(linked(
            script("Parent")
                .variable("::Count_var", "Int", int(1))
                .variable("shared", "Int", int(2)),
        ));
        let child = link(
            &script("Child")
                .parent("Parent")
                .variable("SHARED", "Float", int(3))
                .function(
                    func("F")
                        .op(Opcode::Assign, [id("::count_var"), id("shared")])
                        .op(Opcode::Assign, [id("shared"), id("::Count_var")]),
                )
                .build()
                .objects[0],
            Some(parent),
        )
        .unwrap();
        let [
            Instr::Assign {
                dest: first,
                src: read_child,
            },
            Instr::Assign {
                dest: second,
                src: read_parent,
            },
        ] = &code(&child, "F")[..]
        else {
            panic!("two assigns expected");
        };
        assert_eq!(
            (first.place.clone(), read_child),
            (Place::Member(0), &Operand::Member(2))
        );
        assert_eq!(first.ty, TypeRef::Int);
        assert_eq!(
            (second.place.clone(), read_parent),
            (Place::Member(2), &Operand::Member(0))
        );
        assert_eq!(second.ty, TypeRef::Float);
    }

    #[test]
    fn variable_defaults_take_their_declared_type() {
        let class = linked(
            script("S")
                .variable("i", "Int", none())
                .variable("s", "String", none())
                .variable("f", "Float", int(2))
                .variable("v", "Var", int(2)),
        );
        let initials: Vec<_> = class.variables.iter().map(|v| v.initial.clone()).collect();
        assert_eq!(
            initials,
            [
                Value::Int(0),
                Value::string(""),
                Value::Float(2.0),
                Value::Int(2)
            ]
        );
    }

    #[test]
    fn jumps_become_absolute_targets_and_may_point_one_past_the_end() {
        let class = linked(
            script("S").function(
                func("F")
                    .op(Opcode::Jmp, [int(2)])
                    .op(Opcode::JmpF, [boolean_operand(), int(-1)]),
            ),
        );
        assert_eq!(
            code(&class, "F"),
            [
                Instr::Jump { target: 2 },
                Instr::JumpIf {
                    condition: Operand::Const(Value::Bool(true)),
                    when: false,
                    target: 0,
                },
            ]
        );
    }

    fn boolean_operand() -> pex::Value {
        pex::Value::Bool(true)
    }

    #[test]
    fn jumps_outside_the_function_are_rejected() {
        for offset in [-1, 2] {
            let error = link_one(script("S").function(func("F").op(Opcode::Jmp, [int(offset)])))
                .err()
                .unwrap();
            assert_eq!(
                error,
                LinkError::Instruction {
                    function: n("F"),
                    instruction: 0,
                    opcode: Opcode::Jmp,
                    problem: InstructionProblem::JumpOutOfRange {
                        target: i64::from(offset),
                        length: 1
                    },
                }
            );
        }
    }

    #[test]
    fn malformed_operands_are_rejected() {
        let cases = [
            (
                func("F").op(Opcode::Jmp, [id("x")]),
                InstructionProblem::JumpOffsetNotInteger {
                    found: "identifier",
                },
            ),
            (
                func("F").call(
                    Opcode::CallMethod,
                    [int(1), id("self"), id("::nonevar")],
                    [],
                ),
                InstructionProblem::ExpectedName {
                    index: 0,
                    found: "integer",
                },
            ),
            (
                func("F").op(Opcode::Assign, [int(1), int(2)]),
                InstructionProblem::ExpectedVariable {
                    index: 0,
                    found: "integer",
                },
            ),
        ];
        for (function, expected) in cases {
            let Err(LinkError::Instruction { problem, .. }) =
                link_one(script("S").function(function))
            else {
                panic!("a link error expected");
            };
            assert_eq!(problem, expected);
        }
    }

    #[test]
    fn an_auto_property_needs_its_variable() {
        let error = link_one(script("S").auto_property("P", "Int", "missing"))
            .err()
            .unwrap();
        assert_eq!(
            error,
            LinkError::MissingAutoVariable {
                property: n("P"),
                variable: n("missing")
            }
        );
    }

    #[test]
    fn a_child_state_function_overrides_and_inherits_by_state_name() {
        let parent = Rc::new(linked(
            script("Parent")
                .function(func("Shared"))
                .function(func("ParentOnly"))
                .state("Busy", [func("Shared"), func("BusyOnly")]),
        ));
        let child = link(
            &script("Child")
                .parent("Parent")
                .function(func("Shared"))
                .build()
                .objects[0],
            Some(parent),
        )
        .unwrap();
        let owner = |state: &str, function: &str| {
            child
                .function(&n(state), &n(function))
                .map(|f| (f.script.to_string(), f.state.to_string()))
        };
        assert_eq!(owner("", "Shared"), Some(("Child".into(), String::new())));
        assert_eq!(
            owner("busy", "shared"),
            Some(("Parent".into(), "Busy".into()))
        );
        assert_eq!(
            owner("Busy", "BusyOnly"),
            Some(("Parent".into(), "Busy".into()))
        );
        assert_eq!(
            owner("Busy", "ParentOnly"),
            Some(("Parent".into(), String::new()))
        );
        assert_eq!(
            owner("Other", "Shared"),
            Some(("Child".into(), String::new()))
        );
        assert_eq!(owner("", "Missing"), None);
    }

    #[test]
    fn the_auto_state_is_inherited_when_the_child_has_none() {
        let parent = Rc::new(linked(script("Parent").auto_state("Waiting")));
        let child = link(&script("Child").build().objects[0], Some(parent)).unwrap();
        assert_eq!(child.auto_state, n("Waiting"));
    }

    #[test]
    fn struct_types_qualify_with_the_declaring_script() {
        let class = linked(
            script("Owner")
                .struct_def("Point", &[("x", "Int", none())])
                .variable("p", "Point", none())
                .variable("q", "Other#Pair", none()),
        );
        let point = StructName {
            script: n("Owner"),
            name: n("Point"),
        };
        assert_eq!(class.variables[0].ty, TypeRef::Struct(point.clone()));
        assert_eq!(class.structs[&n("point")].name, point);
        assert_eq!(class.structs[&n("point")].members[0].default, Value::Int(0));
        assert!(matches!(class.variables[1].ty, TypeRef::Struct(_)));
    }
}
