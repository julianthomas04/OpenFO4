//! Loads script classes by name on demand, parents first, and remembers every outcome.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::class::{ScriptClass, StructType};
use super::error::PexError;
use super::link::{LinkError, link};
use super::name::Name;
use super::pex::PexFile;
use super::types::StructName;

/// Parsing and linking one script (its parents not counted) longer than this is reported: on
/// the frame thread it stalls the frame that needed the script.
const SLOW_LINK: Duration = Duration::from_millis(4);

/// Where compiled scripts come from: the bytes of the `.pex` file of a script name, or `None`
/// when there is none. Names may carry `:` namespace separators.
pub trait ScriptSource {
    fn load(&self, name: &str) -> Option<Vec<u8>>;

    /// What the script `name` names besides itself, when the source read it ahead; `None` when
    /// it knows nothing of it.
    fn outline(&self, _name: &str) -> Option<ScriptOutline> {
        None
    }
}

/// The scripts a compiled script names: its parent and the scripts its code reaches
/// (`pex::Object::referenced_scripts`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScriptOutline {
    pub parent: Option<String>,
    pub references: Vec<String>,
}

impl<F: Fn(&str) -> Option<Vec<u8>>> ScriptSource for F {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        self(name)
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LoadError {
    #[error("there is no compiled script")]
    Missing,
    #[error("the compiled script cannot be parsed: {0}")]
    Parse(PexError),
    #[error("the compiled script holds no object of that name")]
    NoObject,
    #[error("the script cannot be linked: {0}")]
    Link(LinkError),
    #[error("the script is part of an inheritance cycle")]
    Cycle,
    #[error("its parent {parent} cannot be loaded: {cause}")]
    Parent { parent: Name, cause: Box<LoadError> },
}

pub(crate) struct Library {
    source: Box<dyn ScriptSource>,
    classes: HashMap<Name, Result<Rc<ScriptClass>, LoadError>>,
    loading: Vec<Name>,
}

impl Library {
    pub fn new(source: Box<dyn ScriptSource>) -> Self {
        Self {
            source,
            classes: HashMap::new(),
            loading: Vec::new(),
        }
    }

    /// The class of `name`, loaded with its parents on first use. A failure is logged once and
    /// returned again on every later request.
    pub fn class(&mut self, name: &Name) -> Result<Rc<ScriptClass>, LoadError> {
        if let Some(cached) = self.classes.get(name) {
            return cached.clone();
        }
        if self.loading.contains(name) {
            return Err(LoadError::Cycle);
        }
        self.loading.push(name.clone());
        let result = self.load(name);
        self.loading.pop();
        if let Err(error) = &result {
            tracing::warn!(target: super::LOG_TARGET, script = %name, "cannot load the script: {error}");
        }
        self.classes.insert(name.clone(), result.clone());
        result
    }

    /// Whether `name` was loaded already, linked or failed.
    pub fn is_known(&self, name: &Name) -> bool {
        self.classes.contains_key(name)
    }

    pub fn outline(&self, name: &str) -> Option<ScriptOutline> {
        self.source.outline(name)
    }

    pub fn struct_type(&mut self, name: &StructName) -> Option<Rc<StructType>> {
        self.class(&name.script)
            .ok()?
            .structs
            .get(&name.name)
            .cloned()
    }

    fn load(&mut self, name: &Name) -> Result<Rc<ScriptClass>, LoadError> {
        let bytes = self.source.load(name.as_str()).ok_or(LoadError::Missing)?;
        let parsing = Instant::now();
        let file = PexFile::parse(&bytes).map_err(LoadError::Parse)?;
        let parsed_in = parsing.elapsed();
        let object = file.object(name).ok_or(LoadError::NoObject)?;
        let parent = if object.parent.is_empty() {
            None
        } else {
            let parent = self
                .class(&object.parent)
                .map_err(|cause| LoadError::Parent {
                    parent: object.parent.clone(),
                    cause: Box::new(cause),
                })?;
            Some(parent)
        };
        let linking = Instant::now();
        let class = link(object, parent).map(Rc::new).map_err(LoadError::Link);
        let took = parsed_in + linking.elapsed();
        if took > SLOW_LINK {
            tracing::warn!(target: super::LOG_TARGET, "script link: {name} took {took:?} to parse and link");
        } else {
            tracing::debug!(target: super::LOG_TARGET, "script link: {name} in {took:?}");
        }
        class
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::test_pex::{func, int, script};

    /// An in-memory source that counts how often each script was asked for.
    fn source(files: Vec<(&str, Vec<u8>)>) -> (Library, Rc<RefCell<HashMap<String, usize>>>) {
        let files: HashMap<String, Vec<u8>> = files
            .into_iter()
            .map(|(name, bytes)| (name.to_ascii_lowercase(), bytes))
            .collect();
        let requests = Rc::new(RefCell::new(HashMap::new()));
        let counter = Rc::clone(&requests);
        let library = Library::new(Box::new(move |name: &str| {
            *counter.borrow_mut().entry(name.to_owned()).or_insert(0) += 1;
            files.get(&name.to_ascii_lowercase()).cloned()
        }));
        (library, requests)
    }

    fn n(text: &str) -> Name {
        Name::new(text)
    }

    #[test]
    fn a_class_is_loaded_with_its_parents() {
        let (mut library, _) = source(vec![
            ("Child", script("Child").parent("Parent").bytes()),
            ("Parent", script("Parent").parent("Root").bytes()),
            ("Root", script("Root").bytes()),
        ]);
        let class = library.class(&n("child")).unwrap();
        let chain: Vec<_> = class.chain().map(|c| c.name.to_string()).collect();
        assert_eq!(chain, ["Child", "Parent", "Root"]);
    }

    #[test]
    fn a_class_is_loaded_once_and_shared() {
        let (mut library, requests) = source(vec![("A", script("A").bytes())]);
        let first = library.class(&n("A")).unwrap();
        let second = library.class(&n("a")).unwrap();
        assert!(Rc::ptr_eq(&first, &second));
        assert_eq!(requests.borrow()["A"], 1);
    }

    #[test]
    fn a_missing_script_is_remembered() {
        let (mut library, requests) = source(vec![]);
        assert_eq!(library.class(&n("Ghost")).err(), Some(LoadError::Missing));
        assert_eq!(library.class(&n("Ghost")).err(), Some(LoadError::Missing));
        assert_eq!(requests.borrow()["Ghost"], 1);
    }

    #[test]
    fn a_missing_parent_fails_the_child() {
        let (mut library, _) = source(vec![("Child", script("Child").parent("Gone").bytes())]);
        assert_eq!(
            library.class(&n("Child")).err(),
            Some(LoadError::Parent {
                parent: n("Gone"),
                cause: Box::new(LoadError::Missing)
            })
        );
    }

    #[test]
    fn an_inheritance_cycle_fails_without_looping() {
        let (mut library, _) = source(vec![
            ("A", script("A").parent("B").bytes()),
            ("B", script("B").parent("A").bytes()),
        ]);
        let error = library.class(&n("A")).err().unwrap();
        assert_eq!(
            error,
            LoadError::Parent {
                parent: n("B"),
                cause: Box::new(LoadError::Parent {
                    parent: n("A"),
                    cause: Box::new(LoadError::Cycle)
                })
            }
        );
    }

    #[test]
    fn unparsable_misnamed_and_unlinkable_scripts_fail_with_their_reason() {
        let (mut library, _) = source(vec![
            ("Broken", vec![1, 2, 3]),
            ("Misnamed", script("Other").bytes()),
            (
                "BadJump",
                script("BadJump")
                    .function(func("F").op(Opcode::Jmp, [int(5)]))
                    .bytes(),
            ),
        ]);
        assert!(matches!(
            library.class(&n("Broken")),
            Err(LoadError::Parse(_))
        ));
        assert_eq!(
            library.class(&n("Misnamed")).err(),
            Some(LoadError::NoObject)
        );
        assert!(matches!(
            library.class(&n("BadJump")),
            Err(LoadError::Link(_))
        ));
    }

    #[test]
    fn struct_types_are_found_through_their_script() {
        let (mut library, _) = source(vec![(
            "Owner",
            script("Owner")
                .struct_def("Point", &[("x", "Int", int(4))])
                .bytes(),
        )]);
        let name = StructName {
            script: n("owner"),
            name: n("POINT"),
        };
        assert_eq!(library.struct_type(&name).unwrap().members.len(), 1);
        let missing = StructName {
            script: n("Owner"),
            name: n("Line"),
        };
        assert!(library.struct_type(&missing).is_none());
    }
}
