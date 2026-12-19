//! Linked instructions: the opcodes of a function with every operand resolved to a slot, a
//! constant or a name, so the interpreter does no string lookups for variables.

use super::name::Name;
use super::types::TypeRef;
use super::value::Value;

/// A value an instruction reads.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Operand {
    /// A parameter, local or temporary of the running function.
    Local(usize),
    /// A variable of the running instance, indexed over its whole inheritance chain.
    Member(usize),
    SelfRef,
    /// `::State`, the name of the state the running instance is in.
    State,
    Const(Value),
    /// An identifier that names nothing the function can see; executing it ends the stack.
    Unresolved(Name),
}

/// A slot an instruction writes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Place {
    Local(usize),
    Member(usize),
    /// `::State`: writing it switches the running instance to the named state.
    State,
    /// `::nonevar`, the compiler's sink for unused results.
    Discard,
    Unresolved(Name),
}

/// A written slot with its declared type, which supplies defaults and cast targets.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Dest {
    pub place: Place,
    pub ty: TypeRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arith {
    IAdd,
    FAdd,
    ISub,
    FSub,
    IMul,
    FMul,
    IDiv,
    FDiv,
    IMod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Comparison {
    Eq,
    Lt,
    Lte,
    Gt,
    Gte,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Search {
    Forward,
    Reverse,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Instr {
    Nop,
    Arith {
        op: Arith,
        dest: Dest,
        a: Operand,
        b: Operand,
    },
    Not {
        dest: Dest,
        src: Operand,
    },
    INeg {
        dest: Dest,
        src: Operand,
    },
    FNeg {
        dest: Dest,
        src: Operand,
    },
    Assign {
        dest: Dest,
        src: Operand,
    },
    /// The target type is the declared type of `dest`.
    Cast {
        dest: Dest,
        src: Operand,
    },
    Compare {
        op: Comparison,
        dest: Dest,
        a: Operand,
        b: Operand,
    },
    /// `target` is an absolute instruction index; the function length means "return".
    Jump {
        target: usize,
    },
    JumpIf {
        condition: Operand,
        when: bool,
        target: usize,
    },
    CallMethod {
        function: Name,
        object: Operand,
        dest: Dest,
        args: Vec<Operand>,
    },
    CallParent {
        function: Name,
        dest: Dest,
        args: Vec<Operand>,
    },
    CallStatic {
        script: Name,
        function: Name,
        dest: Dest,
        args: Vec<Operand>,
    },
    Return {
        value: Operand,
    },
    StrCat {
        dest: Dest,
        a: Operand,
        b: Operand,
    },
    PropGet {
        property: Name,
        object: Operand,
        dest: Dest,
    },
    PropSet {
        property: Name,
        object: Operand,
        value: Operand,
    },
    /// The element type is that of the declared array type of `dest`.
    ArrayCreate {
        dest: Dest,
        length: Operand,
    },
    ArrayLength {
        dest: Dest,
        array: Operand,
    },
    ArrayGet {
        dest: Dest,
        array: Operand,
        index: Operand,
    },
    ArraySet {
        array: Operand,
        index: Operand,
        value: Operand,
    },
    ArrayFind {
        search: Search,
        array: Operand,
        dest: Dest,
        element: Operand,
        start: Operand,
    },
    Is {
        dest: Dest,
        src: Operand,
        target: TypeRef,
    },
    /// The struct type is the declared type of `dest`.
    StructCreate {
        dest: Dest,
    },
    StructGet {
        dest: Dest,
        structure: Operand,
        member: Name,
    },
    StructSet {
        structure: Operand,
        member: Name,
        value: Operand,
    },
    ArrayFindStruct {
        search: Search,
        array: Operand,
        dest: Dest,
        member: Name,
        value: Operand,
        start: Operand,
    },
    ArrayAdd {
        array: Operand,
        element: Operand,
        count: Operand,
    },
    ArrayInsert {
        array: Operand,
        element: Operand,
        index: Operand,
    },
    ArrayRemoveLast {
        array: Operand,
    },
    ArrayRemove {
        array: Operand,
        index: Operand,
        count: Operand,
    },
    ArrayClear {
        array: Operand,
    },
}
