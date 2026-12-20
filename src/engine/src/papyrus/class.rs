//! A script linked for execution: its inheritance chain flattened into lookup tables.

use std::collections::HashMap;
use std::rc::Rc;

use super::code::Instr;
use super::name::Name;
use super::types::{StructName, TypeRef};
use super::value::Value;

pub(crate) struct ScriptClass {
    pub(crate) name: Name,
    pub(crate) parent: Option<Rc<ScriptClass>>,
    /// The state a new instance starts in; empty for the default state.
    pub(crate) auto_state: Name,
    /// Every variable of the chain, the root's first; [`super::code::Operand::Member`] indexes it.
    pub(crate) variables: Vec<VariableDef>,
    /// The slot in `variables` each variable name of the chain resolves to; a child's variable
    /// hides a parent's of the same name.
    pub(crate) members: HashMap<Name, usize>,
    /// Own and inherited properties; a child's property hides a parent's of the same name.
    pub(crate) properties: HashMap<Name, Rc<PropertyDef>>,
    pub(crate) structs: HashMap<Name, Rc<StructType>>,
    /// Functions of the default state, own and inherited.
    pub(crate) default_functions: HashMap<Name, Rc<FunctionDef>>,
    /// Functions of each named state, own and inherited; the default state is not repeated.
    pub(crate) state_functions: HashMap<Name, HashMap<Name, Rc<FunctionDef>>>,
}

pub(crate) struct VariableDef {
    pub name: Name,
    pub ty: TypeRef,
    pub initial: Value,
}

/// A property. Every access is a call of its getter or setter; an auto property has accessors
/// generated over its variable, so reaching another object's property follows the locking rules
/// of calls whatever kind of property it is.
pub(crate) struct PropertyDef {
    pub ty: TypeRef,
    /// The variable of an auto property; attached values fill it directly.
    pub backing: Option<usize>,
    pub getter: Option<Rc<FunctionDef>>,
    pub setter: Option<Rc<FunctionDef>>,
}

pub(crate) struct StructType {
    pub(crate) name: StructName,
    pub(crate) members: Vec<StructMemberDef>,
}

pub(crate) struct StructMemberDef {
    pub name: Name,
    pub ty: TypeRef,
    pub default: Value,
}

pub(crate) struct FunctionDef {
    pub name: Name,
    /// The script that declares the function.
    pub script: Name,
    /// Empty for the default state and for property accessors.
    pub state: Name,
    pub is_native: bool,
    pub params: Vec<TypeRef>,
    pub return_type: TypeRef,
    /// The types of the parameters followed by those of the locals.
    pub local_types: Vec<TypeRef>,
    pub code: Vec<Instr>,
    pub lines: Option<Vec<u16>>,
    /// The parent of the declaring script, where `callparent` resolves.
    pub parent: Option<Rc<ScriptClass>>,
}

impl FunctionDef {
    /// The function as scripts and logs name it, `Script.Function`.
    pub(crate) fn qualified_name(&self) -> String {
        format!("{}.{}", self.script, self.name)
    }
}

impl ScriptClass {
    /// The function `name` as seen in `state`: the state's own or inherited version first, then
    /// the default state's.
    ///
    /// ASSUMED: a function of the current state anywhere in the chain wins over a default-state
    /// function of a child, because states merge by name across inheritance.
    pub(crate) fn function(&self, state: &Name, name: &Name) -> Option<&Rc<FunctionDef>> {
        self.state_functions
            .get(state)
            .and_then(|functions| functions.get(name))
            .or_else(|| self.default_functions.get(name))
    }

    pub(crate) fn property(&self, name: &Name) -> Option<&Rc<PropertyDef>> {
        self.properties.get(name)
    }

    /// The class and its ancestors, the class first.
    pub(crate) fn chain(&self) -> impl Iterator<Item = &ScriptClass> {
        std::iter::successors(Some(self), |class| class.parent.as_deref())
    }

    /// The class or its nearest ancestor that is a native type: one declaring a native function
    /// of its own. Its functions run without a script instance.
    ///
    /// UNVERIFIED (recalled, not checked against the compiler): only a script flagged `Native`
    /// may declare native functions. A native type without native functions of its own is passed
    /// over for its parent; it adds no function a call could reach.
    pub(crate) fn native_base(&self) -> Option<&ScriptClass> {
        self.chain().find(|class| {
            class
                .default_functions
                .values()
                .any(|function| function.is_native && function.script == class.name)
        })
    }

    /// Whether the class is `name` or extends it.
    pub(crate) fn extends(&self, name: &Name) -> bool {
        self.chain().any(|class| &class.name == name)
    }
}

impl StructType {
    pub(crate) fn member_index(&self, name: &Name) -> Option<usize> {
        self.members.iter().position(|member| &member.name == name)
    }
}

impl FunctionDef {
    pub(crate) fn line(&self, instruction: usize) -> Option<u16> {
        self.lines.as_ref()?.get(instruction).copied()
    }
}
