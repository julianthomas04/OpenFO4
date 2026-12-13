//! Papyrus, the game's scripting language: loading of the compiled `.pex` scripts.

pub mod error;
pub mod name;
pub mod opcode;
pub mod pex;
mod reader;
#[cfg(test)]
pub(crate) mod test_pex;

pub use error::{PexError, PexErrorKind};
pub use name::Name;
pub use opcode::Opcode;
pub use pex::PexFile;
