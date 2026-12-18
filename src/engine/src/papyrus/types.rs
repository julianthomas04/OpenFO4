//! Declared Papyrus types, parsed once from the type names a compiled script stores.

use std::fmt;

use super::name::Name;

/// The separator between the owning script and the struct in a qualified struct type name.
const STRUCT_SEPARATOR: char = '#';
const ARRAY_SUFFIX: &str = "[]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeRef {
    None,
    Int,
    Float,
    Bool,
    String,
    Var,
    /// A script or native type such as `ObjectReference`.
    Object(Name),
    Struct(StructName),
    Array(Box<TypeRef>),
}

/// A struct type: the script that declares it and its name within that script.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StructName {
    pub script: Name,
    pub name: Name,
}

impl TypeRef {
    /// Parses a stored type name. `is_own_struct` answers whether an unqualified name is a struct
    /// of the declaring script `own_script`.
    ///
    /// ASSUMED: the compiler qualifies struct types as `Script#Struct`; an unqualified name that
    /// matches a struct of the declaring script is read as that struct rather than as an object
    /// type, so both spellings work.
    pub fn parse(text: &str, own_script: &Name, is_own_struct: &dyn Fn(&Name) -> bool) -> Self {
        if let Some(element) = text.strip_suffix(ARRAY_SUFFIX) {
            return TypeRef::Array(Box::new(Self::parse(element, own_script, is_own_struct)));
        }
        if let Some((script, name)) = text.split_once(STRUCT_SEPARATOR) {
            return TypeRef::Struct(StructName {
                script: Name::new(script),
                name: Name::new(name),
            });
        }
        let name = Name::new(text);
        match text.to_ascii_lowercase().as_str() {
            "" | "none" => TypeRef::None,
            "int" => TypeRef::Int,
            "float" => TypeRef::Float,
            "bool" => TypeRef::Bool,
            "string" => TypeRef::String,
            "var" => TypeRef::Var,
            _ if is_own_struct(&name) => TypeRef::Struct(StructName {
                script: own_script.clone(),
                name,
            }),
            _ => TypeRef::Object(name),
        }
    }
}

impl fmt::Display for TypeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TypeRef::None => f.write_str("None"),
            TypeRef::Int => f.write_str("Int"),
            TypeRef::Float => f.write_str("Float"),
            TypeRef::Bool => f.write_str("Bool"),
            TypeRef::String => f.write_str("String"),
            TypeRef::Var => f.write_str("Var"),
            TypeRef::Object(name) => write!(f, "{name}"),
            TypeRef::Struct(name) => write!(f, "{name}"),
            TypeRef::Array(element) => write!(f, "{element}{ARRAY_SUFFIX}"),
        }
    }
}

impl fmt::Display for StructName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{STRUCT_SEPARATOR}{}", self.script, self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> TypeRef {
        TypeRef::parse(text, &Name::new("Owner"), &|name| {
            name == &Name::new("Point")
        })
    }

    fn object(name: &str) -> TypeRef {
        TypeRef::Object(Name::new(name))
    }

    fn structure(script: &str, name: &str) -> TypeRef {
        TypeRef::Struct(StructName {
            script: Name::new(script),
            name: Name::new(name),
        })
    }

    #[test]
    fn type_names_parse_case_insensitively() {
        let cases = [
            ("Int", TypeRef::Int),
            ("FLOAT", TypeRef::Float),
            ("bool", TypeRef::Bool),
            ("String", TypeRef::String),
            ("var", TypeRef::Var),
            ("None", TypeRef::None),
            ("", TypeRef::None),
            ("ObjectReference", object("ObjectReference")),
            ("DLC01:Script", object("DLC01:Script")),
            ("Other#Pair", structure("Other", "Pair")),
            ("point", structure("Owner", "Point")),
            ("int[]", TypeRef::Array(Box::new(TypeRef::Int))),
            ("Actor[]", TypeRef::Array(Box::new(object("Actor")))),
            (
                "Other#Pair[]",
                TypeRef::Array(Box::new(structure("Other", "Pair"))),
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(parse(text), expected, "{text}");
        }
    }

    #[test]
    fn display_writes_the_stored_spelling_back() {
        for text in ["Int", "Actor[]", "Other#Pair", "Owner#Point[]"] {
            assert_eq!(parse(text).to_string(), text);
        }
    }
}
