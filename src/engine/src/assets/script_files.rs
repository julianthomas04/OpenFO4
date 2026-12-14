//! The compiled Papyrus scripts of the install: read ahead on the cell workers for the scripts a
//! cell attaches, else read from disk the first time the virtual machine asks for a script name;
//! the machine keeps what it read.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::layout::SCRIPTS_DIR;
use crate::papyrus::{LOG_TARGET, Name, PexFile, ScriptOutline, ScriptSource};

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
                tracing::debug!(
                    target: LOG_TARGET,
                    "script load: {name} ({} bytes) in {:?}",
                    bytes.len(),
                    started.elapsed()
                );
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
    /// Scripts the machine asked for that nobody read ahead: each one a read on the frame thread.
    reads_on_demand: AtomicUsize,
}

/// How far the read-ahead follows the scripts an attached script reaches (its parents always):
/// the scripts its code names, and theirs. Deeper ones are read when a script first reaches them.
const READ_AHEAD_DEPTH: usize = 2;

/// The most bytes read ahead and not taken by the machine yet. Scripts reached through the code
/// may never be needed; this bounds what they hold, at a few hundred typical scripts.
const MAX_WAITING_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct ReadAhead {
    /// Lowercased names ever read ahead; each is read once a session.
    requested: HashSet<String>,
    /// What was read and not taken yet; `None` for a script without a compiled file.
    waiting: HashMap<String, Option<Vec<u8>>>,
    waiting_bytes: usize,
    /// What each script read ahead names, by lowercased name.
    outlines: HashMap<String, ScriptOutline>,
}

impl<S: ScriptSource> ScriptPrefetch<S> {
    pub fn new(files: S) -> Self {
        Self {
            files,
            read: Mutex::default(),
            reads_on_demand: AtomicUsize::new(0),
        }
    }

    /// Reads every script of `names` that was never read ahead before, with its parents and the
    /// scripts its code reaches up to [`READ_AHEAD_DEPTH`] steps away, while fewer than
    /// [`MAX_WAITING_BYTES`] wait for the machine.
    pub fn read_ahead<'a>(&self, names: impl IntoIterator<Item = &'a str>) {
        let mut pending: Vec<(String, usize)> =
            names.into_iter().map(|name| (name.to_owned(), 0)).collect();
        while let Some((name, depth)) = pending.pop() {
            let lowered = name.to_ascii_lowercase();
            {
                let mut read = self.lock();
                if read.waiting_bytes >= MAX_WAITING_BYTES {
                    crate::utils::debug_once("papyrus-read-ahead-full", || {
                        format!(
                            "{MAX_WAITING_BYTES} bytes of scripts wait for the machine; reading ahead pauses"
                        )
                    });
                    return;
                }
                if !read.requested.insert(lowered.clone()) {
                    continue;
                }
            }
            let bytes = self.files.load(&name);
            let outline = bytes.as_deref().and_then(|bytes| outline_of(&name, bytes));
            if let Some(outline) = &outline {
                pending.extend(outline.parent.iter().map(|parent| (parent.clone(), depth)));
                if depth < READ_AHEAD_DEPTH {
                    pending.extend(
                        outline
                            .references
                            .iter()
                            .map(|reached| (reached.clone(), depth + 1)),
                    );
                }
            }
            let mut read = self.lock();
            read.waiting_bytes += bytes.as_ref().map_or(0, Vec::len);
            read.waiting.insert(lowered.clone(), bytes);
            if let Some(outline) = outline {
                read.outlines.insert(lowered, outline);
            }
        }
    }

    /// How many scripts the machine had to read itself so far.
    pub fn reads_on_demand(&self) -> usize {
        self.reads_on_demand.load(Ordering::Relaxed)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ReadAhead> {
        self.read.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the compiled script `name` names: its parent and the scripts its code reaches; `None`
/// for a file that cannot be parsed (the machine reports that when it links the script).
fn outline_of(name: &str, bytes: &[u8]) -> Option<ScriptOutline> {
    let file = PexFile::parse(bytes).ok()?;
    let object = file.object(&Name::new(name))?;
    Some(ScriptOutline {
        parent: (!object.parent.is_empty()).then(|| object.parent.as_str().to_owned()),
        references: object.referenced_scripts(),
    })
}

impl<S: ScriptSource> ScriptSource for Arc<ScriptPrefetch<S>> {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        {
            let mut read = self.lock();
            if let Some(bytes) = read.waiting.remove(&name.to_ascii_lowercase()) {
                read.waiting_bytes -= bytes.as_ref().map_or(0, Vec::len);
                return bytes;
            }
        }
        self.reads_on_demand.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let bytes = self.files.load(name);
        let took = started.elapsed();
        if took > SLOW_READ {
            tracing::warn!(target: LOG_TARGET, "script load: {name} was not read ahead and took {took:?} on the frame thread, the frame stalled");
        } else {
            tracing::info!(target: LOG_TARGET, "script load: {name} was not read ahead; read on the frame thread in {took:?}");
        }
        bytes
    }

    fn outline(&self, name: &str) -> Option<ScriptOutline> {
        self.lock()
            .outlines
            .get(&name.to_ascii_lowercase())
            .cloned()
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

    /// `name` holds a local of type `reaches`.
    fn reaching(name: &str, reaches: &str) -> Vec<u8> {
        use crate::papyrus::test_pex::{func, script};
        compiled(script(name).function(func("F").local("x", reaches)))
    }

    #[test]
    fn the_scripts_an_attached_script_reaches_are_read_ahead_two_steps_deep_with_their_outlines() {
        let (reads, files) = counted_files(vec![
            ("A", reaching("A", "B")),
            ("B", reaching("B", "C")),
            ("C", reaching("C", "D")),
            ("D", reaching("D", "E")),
        ]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));

        prefetch.read_ahead(["A"]);

        assert_eq!(*reads.lock().unwrap(), ["a", "b", "c"]);
        assert_eq!(
            prefetch.outline("a"),
            Some(ScriptOutline {
                parent: None,
                references: vec!["B".to_owned()],
            })
        );
        assert_eq!(prefetch.outline("D"), None);
    }

    #[test]
    fn only_scripts_nobody_read_ahead_count_as_reads_on_demand() {
        use crate::papyrus::test_pex::script;
        let (_, files) = counted_files(vec![
            ("A", compiled(script("A"))),
            ("Late", compiled(script("Late"))),
        ]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));
        prefetch.read_ahead(["A"]);

        prefetch.load("A");
        prefetch.load("Late");

        assert_eq!(prefetch.reads_on_demand(), 1);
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

    // Attack test of fix round 2 (review of 93ab71f..d0c19e8).

    /// What the read-ahead holds for good after the machine started: it loaded `ObjectReference`
    /// and `Actor` itself, so the first cell's read-ahead reads them again with what they reach,
    /// and no preload step takes any of it (the machine knows them, so their outlines are not
    /// followed).
    #[test]
    #[ignore = "measurement; needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_what_the_read_ahead_holds_behind_the_native_types_the_machine_loaded() {
        use crate::assets::{AssetRootEnv, resolve_asset_root};
        use crate::papyrus::ScriptVm;
        let root = resolve_asset_root(
            &AssetRootEnv::from_process(),
            Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation");
        let prefetch = Arc::new(ScriptPrefetch::new(InstalledScripts::new(&root)));
        let mut vm = ScriptVm::with_boxed_source(
            Box::new(Arc::clone(&prefetch)),
            Box::new(crate::random::SplitMix64::new(1)),
        );
        for name in ["ObjectReference", "Actor"] {
            vm.preload(name).unwrap();
        }

        prefetch.read_ahead(["ObjectReference"]);

        let read = prefetch.lock();
        let known = read.waiting.keys().filter(|name| vm.is_known(name)).count();
        println!(
            "{} scripts ({} bytes) wait after reading ahead the parent every attached script has; {known} of them the machine knows already",
            read.waiting.len(),
            read.waiting_bytes
        );
    }
}
