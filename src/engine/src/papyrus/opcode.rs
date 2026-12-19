/// The instructions of the Fallout 4 virtual machine. Operands are listed in file order; the
/// call opcodes are followed by a variable number of arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Opcode {
    Nop,
    /// dest, a, b
    IAdd,
    FAdd,
    ISub,
    FSub,
    IMul,
    FMul,
    IDiv,
    FDiv,
    IMod,
    /// dest, src
    Not,
    INeg,
    FNeg,
    Assign,
    Cast,
    /// dest, a, b
    CmpEq,
    CmpLt,
    CmpLte,
    CmpGt,
    CmpGte,
    /// offset in instructions, relative to this instruction
    Jmp,
    /// condition, offset
    JmpT,
    JmpF,
    /// function name, object, dest, then arguments
    CallMethod,
    /// function name, dest, then arguments
    CallParent,
    /// type name, function name, dest, then arguments
    CallStatic,
    /// value
    Return,
    /// dest, a, b
    StrCat,
    /// property name, object, dest
    PropGet,
    /// property name, object, value
    PropSet,
    /// dest, length
    ArrayCreate,
    /// dest, array
    ArrayLength,
    /// dest, array, index
    ArrayGetElement,
    /// array, index, value
    ArraySetElement,
    /// array, dest, element, start index
    ArrayFindElement,
    ArrayRFindElement,
    /// dest, src, type
    Is,
    /// dest
    StructCreate,
    /// dest, struct, member name
    StructGet,
    /// struct, member name, value
    StructSet,
    /// array, dest, member name, value, start index
    ArrayFindStruct,
    ArrayRFindStruct,
    /// array, element, count
    ArrayAdd,
    /// array, element, index
    ArrayInsert,
    /// array
    ArrayRemoveLast,
    /// array, index, count
    ArrayRemove,
    /// array
    ArrayClear,
}

struct Entry {
    opcode: Opcode,
    mnemonic: &'static str,
    operands: usize,
    varargs: bool,
}

const fn entry(opcode: Opcode, mnemonic: &'static str, operands: usize) -> Entry {
    Entry {
        opcode,
        mnemonic,
        operands,
        varargs: false,
    }
}

const fn call_entry(opcode: Opcode, mnemonic: &'static str, operands: usize) -> Entry {
    Entry {
        opcode,
        mnemonic,
        operands,
        varargs: true,
    }
}

/// Indexed by the opcode byte; the one place that knows an opcode's name and operand shape.
const TABLE: [Entry; 47] = [
    entry(Opcode::Nop, "nop", 0),
    entry(Opcode::IAdd, "iadd", 3),
    entry(Opcode::FAdd, "fadd", 3),
    entry(Opcode::ISub, "isub", 3),
    entry(Opcode::FSub, "fsub", 3),
    entry(Opcode::IMul, "imul", 3),
    entry(Opcode::FMul, "fmul", 3),
    entry(Opcode::IDiv, "idiv", 3),
    entry(Opcode::FDiv, "fdiv", 3),
    entry(Opcode::IMod, "imod", 3),
    entry(Opcode::Not, "not", 2),
    entry(Opcode::INeg, "ineg", 2),
    entry(Opcode::FNeg, "fneg", 2),
    entry(Opcode::Assign, "assign", 2),
    entry(Opcode::Cast, "cast", 2),
    entry(Opcode::CmpEq, "cmp_eq", 3),
    entry(Opcode::CmpLt, "cmp_lt", 3),
    entry(Opcode::CmpLte, "cmp_lte", 3),
    entry(Opcode::CmpGt, "cmp_gt", 3),
    entry(Opcode::CmpGte, "cmp_gte", 3),
    entry(Opcode::Jmp, "jmp", 1),
    entry(Opcode::JmpT, "jmpt", 2),
    entry(Opcode::JmpF, "jmpf", 2),
    call_entry(Opcode::CallMethod, "callmethod", 3),
    call_entry(Opcode::CallParent, "callparent", 2),
    call_entry(Opcode::CallStatic, "callstatic", 3),
    entry(Opcode::Return, "return", 1),
    entry(Opcode::StrCat, "strcat", 3),
    entry(Opcode::PropGet, "propget", 3),
    entry(Opcode::PropSet, "propset", 3),
    entry(Opcode::ArrayCreate, "array_create", 2),
    entry(Opcode::ArrayLength, "array_length", 2),
    entry(Opcode::ArrayGetElement, "array_getelement", 3),
    entry(Opcode::ArraySetElement, "array_setelement", 3),
    entry(Opcode::ArrayFindElement, "array_findelement", 4),
    entry(Opcode::ArrayRFindElement, "array_rfindelement", 4),
    entry(Opcode::Is, "is", 3),
    entry(Opcode::StructCreate, "struct_create", 1),
    entry(Opcode::StructGet, "struct_get", 3),
    entry(Opcode::StructSet, "struct_set", 3),
    entry(Opcode::ArrayFindStruct, "array_findstruct", 5),
    entry(Opcode::ArrayRFindStruct, "array_rfindstruct", 5),
    entry(Opcode::ArrayAdd, "array_add", 3),
    entry(Opcode::ArrayInsert, "array_insert", 3),
    entry(Opcode::ArrayRemoveLast, "array_removelast", 1),
    entry(Opcode::ArrayRemove, "array_remove", 3),
    entry(Opcode::ArrayClear, "array_clear", 1),
];

impl Opcode {
    /// Every opcode, in the order of its byte.
    pub fn all() -> impl Iterator<Item = Opcode> {
        TABLE.iter().map(|entry| entry.opcode)
    }

    pub fn from_byte(byte: u8) -> Option<Opcode> {
        TABLE.get(usize::from(byte)).map(|entry| entry.opcode)
    }

    pub fn byte(self) -> u8 {
        self as u8
    }

    fn entry(self) -> &'static Entry {
        &TABLE[self as usize]
    }

    pub fn mnemonic(self) -> &'static str {
        self.entry().mnemonic
    }

    /// The number of operands before the variable arguments of a call.
    pub fn operand_count(self) -> usize {
        self.entry().operands
    }

    /// Whether the fixed operands are followed by a counted list of arguments.
    pub fn has_varargs(self) -> bool {
        self.entry().varargs
    }
}

impl std::fmt::Display for Opcode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.mnemonic())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_indexed_by_the_opcode_byte() {
        for (index, entry) in TABLE.iter().enumerate() {
            assert_eq!(entry.opcode as usize, index, "{}", entry.mnemonic);
        }
    }

    #[test]
    fn bytes_up_to_46_are_opcodes_and_47_is_not() {
        assert_eq!(Opcode::all().count(), 47);
        assert_eq!(Opcode::from_byte(46), Some(Opcode::ArrayClear));
        assert_eq!(Opcode::from_byte(47), None);
        assert_eq!(Opcode::from_byte(255), None);
    }

    #[test]
    fn mnemonics_are_unique() {
        let mut names: Vec<_> = Opcode::all().map(Opcode::mnemonic).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 47);
    }

    #[test]
    fn only_the_three_call_opcodes_take_varargs() {
        let calls: Vec<_> = Opcode::all().filter(|op| op.has_varargs()).collect();
        assert_eq!(
            calls,
            [Opcode::CallMethod, Opcode::CallParent, Opcode::CallStatic]
        );
    }
}
