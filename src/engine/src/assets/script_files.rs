//! The compiled Papyrus scripts of the install: read ahead on the cell workers for the scripts a
//! cell attaches, else read from disk the first time the virtual machine asks for a script name;
//! the machine keeps what it read.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::layout::SCRIPTS_DIR;
use crate::papyrus::{LOG_TARGET, Name, PexFile, ScriptSource};

const EXTENSION: &str = "pex";
/// A single read longer than this is reported: it stalls the frame that asked for the script.
const SLOW_READ: Duration = Duration::from_millis(4);

/// The `.pex` files below `<asset root>/scripts`.
pub struct InstalledScripts {
    folder: PathBuf,
}

impl InstalledScripts {
    pub fn new(asset_root: &Path) -> Self {
        Self {
            folder: asset_root.join(SCRIPTS_DIR),
        }
    }

    /// Where the script `name` is: lowercased, `:` as the folder separator, as the installer puts
    /// it (`ScriptPaths.OfScriptName`). `None` for a name that would leave the folder.
    pub fn path_of(&self, name: &str) -> Option<PathBuf> {
        let lowered = format!("{}.{EXTENSION}", name.to_ascii_lowercase());
        let mut path = self.folder.clone();
        for segment in lowered.split(':') {
            if segment.is_empty() || segment.starts_with('.') || segment.contains(['/', '\\']) {
                return None;
            }
            path.push(segment);
        }
        Some(path)
    }
}

impl ScriptSource for InstalledScripts {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        let Some(path) = self.path_of(name) else {
            tracing::warn!(target: LOG_TARGET, "the script name {name:?} is not a valid script path");
            return None;
        };
        let started = Instant::now();
        match std::fs::read(&path) {
            Ok(bytes) => {
                let took = started.elapsed();
                if took > SLOW_READ {
                    tracing::warn!(
                        target: LOG_TARGET,
                        "script load: {name} ({} bytes) took {took:?}, the frame stalled",
                        bytes.len()
                    );
                } else {
                    tracing::info!(
                        target: LOG_TARGET,
                        "script load: {name} ({} bytes) in {took:?}",
                        bytes.len()
                    );
                }
                Some(bytes)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!(target: LOG_TARGET, "script load: {name} has no compiled file at {}", path.display());
                None
            }
            Err(error) => {
                tracing::error!(target: LOG_TARGET, "script load: {name} cannot be read from {}: {error}", path.display());
                None
            }
        }
    }
}

/// Script bytes read ahead off the main thread. A cell worker reads the scripts its references
/// attach, and the parents of each, before the cell is drawn; the machine on the main thread takes
/// them from here and only reads the scripts nobody read ahead (classes its scripts reach while
/// running, or bytes of a cell result that never arrived).
pub struct ScriptPrefetch<S> {
    files: S,
    read: Mutex<ReadAhead>,
}

#[derive(Default)]
struct ReadAhead {
    /// Lowercased names ever read ahead; each is read once a session.
    requested: HashSet<String>,
    /// What was read and not taken yet; `None` for a script without a compiled file.
    waiting: HashMap<String, Option<Vec<u8>>>,
}

impl<S: ScriptSource> ScriptPrefetch<S> {
    pub fn new(files: S) -> Self {
        Self {
            files,
            read: Mutex::default(),
        }
    }

    /// Reads every script of `names`, and its parents, that was never read ahead before.
    pub fn read_ahead<'a>(&self, names: impl IntoIterator<Item = &'a str>) {
        let mut pending: Vec<String> = names.into_iter().map(str::to_owned).collect();
        while let Some(name) = pending.pop() {
            let lowered = name.to_ascii_lowercase();
            if !self.lock().requested.insert(lowered.clone()) {
                continue;
            }
            let bytes = self.files.load(&name);
            if let Some(parent) = bytes.as_deref().and_then(|bytes| parent_of(&name, bytes)) {
                pending.push(parent);
            }
            self.lock().waiting.insert(lowered, bytes);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ReadAhead> {
        self.read.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The parent script `name` extends, as its compiled file names it; `None` for a script without
/// one or a file that cannot be parsed (the machine reports that when it links the script).
fn parent_of(name: &str, bytes: &[u8]) -> Option<String> {
    let file = PexFile::parse(bytes).ok()?;
    let parent = &file.object(&Name::new(name))?.parent;
    (!parent.is_empty()).then(|| parent.as_str().to_owned())
}

impl<S: ScriptSource> ScriptSource for Arc<ScriptPrefetch<S>> {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        if let Some(bytes) = self.lock().waiting.remove(&name.to_ascii_lowercase()) {
            return bytes;
        }
        tracing::debug!(target: LOG_TARGET, "script {name} was not read ahead; reading it now");
        self.files.load(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_namespaced_name_is_a_lowercased_path_below_the_scripts_folder() {
        let scripts = InstalledScripts::new(Path::new("root"));

        assert_eq!(
            scripts.path_of("Fragments:Quests:QF_X"),
            Some(PathBuf::from("root/scripts/fragments/quests/qf_x.pex"))
        );
    }

    #[test]
    fn names_that_would_leave_the_folder_have_no_path() {
        let scripts = InstalledScripts::new(Path::new("root"));
        for name in ["..:Secret", "A::B", "A/B", "", "a\\b", "A:"] {
            assert_eq!(scripts.path_of(name), None, "{name:?}");
        }
    }

    #[test]
    fn a_present_file_loads_and_a_missing_one_is_none() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("scripts/ns")).unwrap();
        std::fs::write(root.path().join("scripts/ns/thing.pex"), [1, 2, 3]).unwrap();
        let scripts = InstalledScripts::new(root.path());

        assert_eq!(scripts.load("NS:Thing"), Some(vec![1, 2, 3]));
        assert_eq!(scripts.load("NS:Ghost"), None);
    }

    fn counted_files(
        files: Vec<(&'static str, Vec<u8>)>,
    ) -> (Arc<Mutex<Vec<String>>>, impl ScriptSource) {
        let reads = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&reads);
        let source = move |name: &str| {
            seen.lock().unwrap().push(name.to_ascii_lowercase());
            files
                .iter()
                .find(|(file, _)| file.eq_ignore_ascii_case(name))
                .map(|(_, bytes)| bytes.clone())
        };
        (reads, source)
    }

    fn compiled(builder: crate::papyrus::test_pex::ObjectBuilder) -> Vec<u8> {
        crate::papyrus::test_pex::write(&builder.build()).bytes
    }

    #[test]
    fn a_script_read_ahead_comes_with_its_parents_and_reaches_the_machine_without_a_second_read() {
        use crate::papyrus::test_pex::script;
        let (reads, files) = counted_files(vec![
            ("Child", compiled(script("Child").parent("Base"))),
            ("Base", compiled(script("Base"))),
        ]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));

        prefetch.read_ahead(["Child"]);
        let read_ahead = reads.lock().unwrap().clone();
        let child = prefetch.load("CHILD");
        let base = prefetch.load("base");

        assert_eq!(read_ahead, ["child", "base"]);
        assert!(child.is_some() && base.is_some());
        assert_eq!(*reads.lock().unwrap(), ["child", "base"]);
    }

    #[test]
    fn a_script_is_read_ahead_once_and_one_nobody_read_ahead_is_read_when_asked_for() {
        use crate::papyrus::test_pex::script;
        let (reads, files) = counted_files(vec![("A", compiled(script("A")))]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));

        prefetch.read_ahead(["A", "a", "Missing"]);
        prefetch.read_ahead(["A"]);
        let missing = prefetch.load("Missing");
        let later = prefetch.load("Later");

        assert_eq!((missing, later), (None, None));
        assert_eq!(*reads.lock().unwrap(), ["missing", "a", "later"]);
    }
}
