/// A compiled script that cannot be loaded, with the byte offset where the problem was found.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("at offset {offset}: {kind}")]
pub struct PexError {
    pub offset: usize,
    pub kind: PexErrorKind,
}

impl PexError {
    pub fn new(offset: usize, kind: PexErrorKind) -> Self {
        Self { offset, kind }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PexErrorKind {
    #[error("unexpected end of data while reading {expected}")]
    Truncated { expected: &'static str },
    #[error("bad magic {found:#010x}, expected 0xfa57c0de")]
    BadMagic { found: u32 },
    #[error(
        "unsupported version {major}.{minor} for game id {game_id}, expected 3.9 for game id 2"
    )]
    UnsupportedVersion { major: u8, minor: u8, game_id: u16 },
    #[error("{expected} is not valid UTF-8")]
    InvalidUtf8 { expected: &'static str },
    #[error("string index {index} is out of range, the string table has {count} entries")]
    StringIndexOutOfRange { index: u16, count: usize },
    #[error("unknown opcode {opcode}")]
    UnknownOpcode { opcode: u8 },
    #[error("unknown value tag {tag}")]
    UnknownValueTag { tag: u8 },
    #[error("the {opcode} argument count is a {found} value, expected an integer")]
    VarargCountNotInteger {
        opcode: &'static str,
        found: &'static str,
    },
    #[error("the {opcode} argument count {count} is negative")]
    NegativeVarargCount { opcode: &'static str, count: i32 },
    #[error("object declares {declared} bytes but occupies {actual}")]
    ObjectSizeMismatch { declared: u32, actual: usize },
    #[error("{count} bytes follow the last object")]
    TrailingBytes { count: usize },
}
