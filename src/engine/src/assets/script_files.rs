//! The compiled Papyrus scripts of the install: read ahead on the cell workers for the scripts a
//! cell attaches, else read from disk the first time the virtual machine asks for a script name;
//! the machine keeps what it read.

use std::collections::{HashMap, VecDeque};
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
/// attach, their parents and what their code reaches, before the cell is drawn; the machine on the
/// main thread takes them from here and only reads the scripts nobody read ahead.
pub struct ScriptPrefetch<S> {
    files: S,
    read: Mutex<ReadAhead>,
    /// Scripts the machine asked for that nobody read ahead: each one a read on the frame thread.
    reads_on_demand: AtomicUsize,
}

/// What one [`ScriptPrefetch::read_ahead`] call read itself: scripts other calls read are not
/// counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadAheadReport {
    pub scripts: usize,
    pub bytes: usize,
}

/// How many steps of "the scripts its code names" the read-ahead follows from an attached
/// script (parents always), and the preload steps of an attach with it: deeper scripts are read
/// and linked when a running script first reaches them.
pub const SCRIPT_REACH: usize = 2;

/// The native types every placed reference's scripts extend: read ahead while the game loads and
/// linked when the machine starts, so no frame reads or links them.
pub const REFERENCE_SCRIPTS: [&str; 2] = ["ObjectReference", "Actor"];

/// The native types of the quests and aliases the quest system owns: linked when the machine
/// starts, as the quest and alias scripts and the property values naming them need them.
pub const QUEST_SCRIPTS: [&str; 5] = [
    "Quest",
    "Alias",
    "ReferenceAlias",
    "RefCollectionAlias",
    "LocationAlias",
];

/// The most bytes read ahead and not taken by the machine yet. Beyond it the oldest waiting
/// scripts are dropped (read again when needed), so reading ahead never stops for good.
const MAX_WAITING_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct ReadAhead {
    /// What the read-ahead did with each script, by lowercased name.
    scripts: HashMap<String, Entry>,
    /// The scripts whose bytes wait, oldest first; an entry no longer waiting is skipped.
    arrival: VecDeque<String>,
    waiting_bytes: usize,
    /// How many waiting scripts were dropped to stay within [`MAX_WAITING_BYTES`].
    dropped: usize,
}

enum Entry {
    /// A worker reads it now; its reach is followed this far once it arrives, the most any
    /// read-ahead asked for meanwhile.
    Reading { reach: usize },
    /// Read and not taken; `None` bytes for a script without a compiled file. Its reach was
    /// followed `reach` steps.
    Waiting {
        bytes: Option<Vec<u8>>,
        outline: Option<ScriptOutline>,
        reach: usize,
    },
    /// The machine has it (taken from here or read itself), so what it reaches is the machine's
    /// business: the read-ahead never reads it or follows it again.
    Taken,
}

/// What the machine gets from the read-ahead for a script.
enum Taken {
    /// Its bytes, `None` for a script without a compiled file.
    ReadAhead(Option<Vec<u8>>),
    NotReadAhead,
}

/// What the read-ahead does with a script it reaches.
enum Step {
    Skip,
    Read,
    /// Already waiting; follow its reach further.
    Follow(ScriptOutline),
}

impl<S: ScriptSource> ScriptPrefetch<S> {
    pub fn new(files: S) -> Self {
        Self {
            files,
            read: Mutex::default(),
            reads_on_demand: AtomicUsize::new(0),
        }
    }

    /// Reads every script of `names` the machine does not have, with its parents and the scripts
    /// its code reaches up to `reach` steps away. A script read before is not read again; when it
    /// waits and was followed fewer steps, its reach is followed further.
    pub fn read_ahead<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
        reach: usize,
    ) -> ReadAheadReport {
        let mut report = ReadAheadReport::default();
        let mut pending: Vec<(String, usize)> = names
            .into_iter()
            .map(|name| (name.to_owned(), reach))
            .collect();
        while let Some((name, mut reach)) = pending.pop() {
            let lowered = name.to_ascii_lowercase();
            let step = self.lock().step(&lowered, reach);
            let outline = match step {
                Step::Skip => continue,
                Step::Follow(outline) => Some(outline),
                Step::Read => {
                    let bytes = self.files.load(&name);
                    report.scripts += 1;
                    report.bytes += bytes.as_ref().map_or(0, Vec::len);
                    let outline = bytes.as_deref().and_then(|bytes| outline_of(&name, bytes));
                    match self.lock().arrived(lowered, bytes, outline.clone()) {
                        Some(asked) => {
                            reach = asked;
                            outline
                        }
                        None => None,
                    }
                }
            };
            if let Some(outline) = outline {
                pending.extend(outline.parent.map(|parent| (parent, reach)));
                if let Some(further) = reach.checked_sub(1) {
                    pending.extend(
                        outline
                            .references
                            .into_iter()
                            .map(|reached| (reached, further)),
                    );
                }
            }
        }
        report
    }

    /// [`Self::read_ahead`] over `threads` threads, each taking every `threads`-th name: a file
    /// read waits on the disk, so reads in flight together finish in a fraction of the time one
    /// after another take. Returns what all threads read.
    pub fn read_ahead_across(&self, names: &[&str], reach: usize, threads: usize) -> ReadAheadReport
    where
        S: Sync,
    {
        let threads = threads.clamp(1, names.len().max(1));
        std::thread::scope(|scope| {
            let readers: Vec<_> = (0..threads)
                .map(|first| {
                    let share = names.iter().skip(first).step_by(threads).copied();
                    scope.spawn(move || self.read_ahead(share, reach))
                })
                .collect();
            readers
                .into_iter()
                .map(|reader| match reader.join() {
                    Ok(report) => report,
                    Err(panic) => std::panic::resume_unwind(panic),
                })
                .fold(ReadAheadReport::default(), |total, report| {
                    ReadAheadReport {
                        scripts: total.scripts + report.scripts,
                        bytes: total.bytes + report.bytes,
                    }
                })
        })
    }

    /// How many scripts the machine had to read itself so far.
    pub fn reads_on_demand(&self) -> usize {
        self.reads_on_demand.load(Ordering::Relaxed)
    }

    /// How many read-ahead scripts were dropped unused because more than 16 MiB waited for the
    /// machine; each is read again when needed, on the frame thread.
    pub fn dropped_for_size(&self) -> usize {
        self.lock().dropped
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ReadAhead> {
        self.read.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ReadAhead {
    fn step(&mut self, lowered: &str, reach: usize) -> Step {
        match self.scripts.get_mut(lowered) {
            None => {
                self.scripts
                    .insert(lowered.to_owned(), Entry::Reading { reach });
                Step::Read
            }
            Some(Entry::Reading { reach: asked }) => {
                *asked = (*asked).max(reach);
                Step::Skip
            }
            Some(Entry::Waiting {
                outline: Some(outline),
                reach: followed,
                ..
            }) if *followed < reach => {
                *followed = reach;
                Step::Follow(outline.clone())
            }
            Some(_) => Step::Skip,
        }
    }

    /// Keeps what a worker read, unless the machine took the script meanwhile, then drops the
    /// oldest waiting scripts while more than [`MAX_WAITING_BYTES`] wait. Returns how far to
    /// follow its reach: the most any read-ahead asked for while it was read; `None` when the
    /// machine took it (then its reach is the machine's).
    fn arrived(
        &mut self,
        lowered: String,
        bytes: Option<Vec<u8>>,
        outline: Option<ScriptOutline>,
    ) -> Option<usize> {
        let Some(Entry::Reading { reach }) = self.scripts.get(&lowered) else {
            return None;
        };
        let reach = *reach;
        self.waiting_bytes += bytes.as_ref().map_or(0, Vec::len);
        self.arrival.push_back(lowered.clone());
        self.scripts.insert(
            lowered,
            Entry::Waiting {
                bytes,
                outline,
                reach,
            },
        );
        while self.waiting_bytes > MAX_WAITING_BYTES {
            let Some(oldest) = self.arrival.pop_front() else {
                break;
            };
            if let Some(Entry::Waiting { bytes, .. }) = self.scripts.get(&oldest) {
                self.waiting_bytes -= bytes.as_ref().map_or(0, Vec::len);
                self.scripts.remove(&oldest);
                self.dropped += 1;
                crate::utils::debug_once("papyrus-read-ahead-full", || {
                    format!(
                        "more than {MAX_WAITING_BYTES} bytes of scripts wait for the machine; the oldest are dropped and read again when needed"
                    )
                });
            }
        }
        Some(reach)
    }

    /// The machine takes `lowered`: what the read-ahead read of it, if anything.
    fn take(&mut self, lowered: &str) -> Taken {
        match self.scripts.insert(lowered.to_owned(), Entry::Taken) {
            Some(Entry::Waiting { bytes, .. }) => {
                self.waiting_bytes -= bytes.as_ref().map_or(0, Vec::len);
                Taken::ReadAhead(bytes)
            }
            Some(Entry::Reading { .. } | Entry::Taken) | None => Taken::NotReadAhead,
        }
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
        let taken = self.lock().take(&name.to_ascii_lowercase());
        if let Taken::ReadAhead(bytes) = taken {
            return bytes;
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
        match self.lock().scripts.get(&name.to_ascii_lowercase()) {
            Some(Entry::Waiting { outline, .. }) => outline.clone(),
            Some(Entry::Reading { .. } | Entry::Taken) | None => None,
        }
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
    fn read_ahead_across_threads_reads_every_script_once_with_files_in_flight_together() {
        use std::sync::atomic::AtomicUsize;
        let files: Vec<(String, Vec<u8>)> = (0..16)
            .map(|index| {
                (
                    format!("S{index}"),
                    reaching(&format!("S{index}"), "Shared"),
                )
            })
            .chain([("Shared".to_owned(), reaching("Shared", "Shared"))])
            .collect();
        let (in_flight, most_in_flight) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let reads = Mutex::new(Vec::new());
        let source = |name: &str| {
            let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            most_in_flight.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(20));
            in_flight.fetch_sub(1, Ordering::SeqCst);
            reads.lock().unwrap().push(name.to_ascii_lowercase());
            files
                .iter()
                .find(|(file, _)| file.eq_ignore_ascii_case(name))
                .map(|(_, bytes)| bytes.clone())
        };
        let prefetch = ScriptPrefetch::new(source);
        let names: Vec<&str> = files
            .iter()
            .take(16)
            .map(|(name, _)| name.as_str())
            .collect();

        let report = prefetch.read_ahead_across(&names, SCRIPT_REACH, 4);

        let mut read = reads.lock().unwrap().clone();
        read.sort_unstable();
        let mut expected: Vec<String> = files
            .iter()
            .map(|(name, _)| name.to_ascii_lowercase())
            .collect();
        expected.sort_unstable();
        assert_eq!(read, expected, "each script is read once");
        assert_eq!(report.scripts, 17);
        assert_eq!(
            report.bytes,
            files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>()
        );
        assert!(
            most_in_flight.load(Ordering::SeqCst) > 1,
            "the reads ran one after another"
        );
    }

    #[test]
    fn read_ahead_across_no_names_reads_nothing() {
        let (reads, files) = counted_files(Vec::new());
        let prefetch = ScriptPrefetch::new(files);

        assert_eq!(
            prefetch.read_ahead_across(&[], SCRIPT_REACH, 8),
            ReadAheadReport::default()
        );
        assert!(reads.lock().unwrap().is_empty());
    }

    #[test]
    fn a_script_read_ahead_comes_with_its_parents_and_reaches_the_machine_without_a_second_read() {
        use crate::papyrus::test_pex::script;
        let (reads, files) = counted_files(vec![
            ("Child", compiled(script("Child").parent("Base"))),
            ("Base", compiled(script("Base"))),
        ]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));

        prefetch.read_ahead(["Child"], SCRIPT_REACH);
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

        prefetch.read_ahead(["A"], SCRIPT_REACH);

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
        prefetch.read_ahead(["A"], SCRIPT_REACH);

        prefetch.load("A");
        prefetch.load("Late");

        assert_eq!(prefetch.reads_on_demand(), 1);
    }

    #[test]
    fn a_script_is_read_ahead_once_and_one_nobody_read_ahead_is_read_when_asked_for() {
        use crate::papyrus::test_pex::script;
        let (reads, files) = counted_files(vec![("A", compiled(script("A")))]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));

        prefetch.read_ahead(["A", "a", "Missing"], SCRIPT_REACH);
        prefetch.read_ahead(["A"], SCRIPT_REACH);
        let missing = prefetch.load("Missing");
        let later = prefetch.load("Later");

        assert_eq!((missing, later), (None, None));
        assert_eq!(*reads.lock().unwrap(), ["missing", "a", "later"]);
    }

    #[test]
    fn a_script_the_machine_read_itself_is_never_read_ahead_or_followed_later() {
        let (reads, files) =
            counted_files(vec![("A", reaching("A", "B")), ("B", reaching("B", "C"))]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));
        prefetch.load("A");

        prefetch.read_ahead(["A"], SCRIPT_REACH);

        assert_eq!(*reads.lock().unwrap(), ["a"]);
    }

    #[test]
    fn a_waiting_script_reached_shallow_has_its_reach_followed_when_it_is_attached_itself() {
        let (reads, files) = counted_files(vec![
            ("Root", reaching("Root", "Mid")),
            ("Mid", reaching("Mid", "Deep")),
            ("Deep", reaching("Deep", "Deeper")),
            ("Deeper", reaching("Deeper", "Deepest")),
        ]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));
        prefetch.read_ahead(["Root"], 1);

        prefetch.read_ahead(["Mid"], SCRIPT_REACH);

        assert_eq!(*reads.lock().unwrap(), ["root", "mid", "deep", "deeper"]);
    }

    #[test]
    fn beyond_the_waiting_bytes_the_oldest_waiting_script_is_dropped_and_reading_ahead_goes_on() {
        let big = vec![0_u8; MAX_WAITING_BYTES];
        let (reads, files) = counted_files(vec![("Old", big.clone()), ("New", big)]);
        let prefetch = Arc::new(ScriptPrefetch::new(files));
        prefetch.read_ahead(["Old"], 0);
        assert_eq!(prefetch.dropped_for_size(), 0);

        prefetch.read_ahead(["New"], 0);
        assert_eq!(prefetch.dropped_for_size(), 1);
        let new = prefetch.load("New");
        prefetch.load("Old");

        assert_eq!(new.map(|bytes| bytes.len()), Some(MAX_WAITING_BYTES));
        assert_eq!(*reads.lock().unwrap(), ["old", "new", "old"]);
        assert_eq!(prefetch.reads_on_demand(), 1);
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

        prefetch.read_ahead(["ObjectReference"], SCRIPT_REACH);

        let read = prefetch.lock();
        let waiting: Vec<&String> = read
            .scripts
            .iter()
            .filter(|(_, entry)| matches!(entry, Entry::Waiting { .. }))
            .map(|(name, _)| name)
            .collect();
        let known = waiting.iter().filter(|name| vm.is_known(name)).count();
        println!(
            "{} scripts ({} bytes) wait after reading ahead the parent every attached script has; {known} of them the machine knows already",
            waiting.len(),
            read.waiting_bytes
        );
    }

    // Attack tests of fix round 3 (review of 0d7f156..0aecc4d).

    /// Four cell workers read ahead overlapping sets of large and small scripts, past the waiting
    /// bytes many times, while the machine takes each script once. Nothing hangs, the machine gets
    /// every script's own bytes, and the waiting bytes are exactly the bytes of the waiting
    /// scripts, each once in the arrival order.
    #[test]
    fn workers_and_the_machine_at_once_never_hang_and_keep_the_byte_accounting_exact() {
        use crate::random::{RandomSource, SplitMix64};
        use std::collections::HashSet;
        use std::sync::mpsc;
        const BLOBS: usize = 24;
        const BLOB_BYTES: usize = 3 * 1024 * 1024;
        let blob_name = |index: usize| format!("Blob{index}");
        let mut files: Vec<(&'static str, Vec<u8>)> = (0..BLOBS)
            .map(|index| {
                let name: &'static str = Box::leak(blob_name(index).into_boxed_str());
                #[expect(clippy::cast_possible_truncation, reason = "BLOBS is below 256")]
                (name, vec![index as u8; BLOB_BYTES])
            })
            .collect();
        files.extend([
            ("A", reaching("A", "B")),
            ("B", reaching("B", "C")),
            ("C", reaching("C", "Blob0")),
        ]);
        let expected: HashMap<String, Vec<u8>> = files
            .iter()
            .map(|(name, bytes)| (name.to_ascii_lowercase(), bytes.clone()))
            .collect();
        let (_, source) = counted_files(files);
        let prefetch = Arc::new(ScriptPrefetch::new(source));
        let names: Vec<String> = expected.keys().cloned().collect();

        let (done, finished) = mpsc::channel();
        let mut workers = Vec::new();
        for seed in 0..4_u64 {
            let (prefetch, names, done) = (Arc::clone(&prefetch), names.clone(), done.clone());
            workers.push(std::thread::spawn(move || {
                let mut random = SplitMix64::new(seed);
                for _ in 0..40 {
                    let cell: Vec<&str> = (0..4)
                        .map(|_| names[random.below(names.len())].as_str())
                        .collect();
                    prefetch.read_ahead(cell, SCRIPT_REACH);
                }
                done.send(()).unwrap();
            }));
        }
        let machine = {
            let (prefetch, names, done) = (Arc::clone(&prefetch), names.clone(), done.clone());
            std::thread::spawn(move || {
                let mut random = SplitMix64::new(99);
                let mut known = HashSet::new();
                let mut got = Vec::new();
                for _ in 0..200 {
                    let name = &names[random.below(names.len())];
                    if known.insert(name.clone()) {
                        got.push((name.clone(), prefetch.load(name)));
                    }
                }
                done.send(()).unwrap();
                got
            })
        };
        for _ in 0..5 {
            finished
                .recv_timeout(std::time::Duration::from_secs(120))
                .expect("a worker or the machine hangs");
        }
        for worker in workers {
            worker.join().unwrap();
        }
        let got = machine.join().unwrap();

        for (name, bytes) in got {
            assert_eq!(bytes.as_ref(), Some(&expected[&name]), "{name}");
        }
        let read = prefetch.lock();
        let waiting: Vec<(&String, usize)> = read
            .scripts
            .iter()
            .filter_map(|(name, entry)| match entry {
                Entry::Waiting { bytes, .. } => Some((name, bytes.as_ref().map_or(0, Vec::len))),
                Entry::Reading { .. } | Entry::Taken => None,
            })
            .collect();
        assert_eq!(
            read.waiting_bytes,
            waiting.iter().map(|(_, bytes)| bytes).sum::<usize>()
        );
        assert!(read.waiting_bytes <= MAX_WAITING_BYTES);
        for (name, _) in &waiting {
            assert_eq!(
                read.arrival.iter().filter(|queued| queued == name).count(),
                1,
                "{name}"
            );
        }
        assert!(
            !read
                .scripts
                .values()
                .any(|entry| matches!(entry, Entry::Reading { .. }))
        );
    }

    /// A worker reads `Mid` as a script one step away from its attached one (reach 1) while
    /// another cell attaches `Mid` itself (reach 2). The second read ahead skips it as being
    /// read, so `Mid` ends followed one step: `Deeper`, two steps from the attached `Mid`, is
    /// never read ahead and the machine reads it on the frame thread.
    #[test]
    fn a_script_reached_with_more_reach_while_it_is_being_read_is_followed_that_far() {
        use std::sync::mpsc;
        let (reading, started) = mpsc::channel::<()>();
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let files = [
            ("Mid", reaching("Mid", "Deep")),
            ("Deep", reaching("Deep", "Deeper")),
            ("Deeper", reaching("Deeper", "Deepest")),
        ];
        let reading = Mutex::new(reading);
        let source = move |name: &str| {
            if name.eq_ignore_ascii_case("Mid") {
                reading.lock().unwrap().send(()).unwrap();
                gate.lock().unwrap().recv().unwrap();
            }
            files
                .iter()
                .find(|(file, _)| file.eq_ignore_ascii_case(name))
                .map(|(_, bytes)| bytes.clone())
        };
        let prefetch = Arc::new(ScriptPrefetch::new(source));
        let first = {
            let prefetch = Arc::clone(&prefetch);
            std::thread::spawn(move || prefetch.read_ahead(["Mid"], 1))
        };
        started.recv().unwrap();

        prefetch.read_ahead(["Mid"], SCRIPT_REACH);
        release.send(()).unwrap();
        first.join().unwrap();

        assert!(
            prefetch.outline("Deeper").is_some(),
            "Deeper was not read ahead"
        );
    }

    /// The machine takes a script while a worker still reads it ahead: the worker's bytes are
    /// dropped and its reach is not followed (the script is the machine's now).
    #[test]
    fn bytes_of_a_script_the_machine_took_while_it_was_read_ahead_are_dropped() {
        use std::sync::mpsc;
        let (reading, started) = mpsc::channel::<()>();
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let reading = Mutex::new(reading);
        let first_read = std::sync::atomic::AtomicBool::new(true);
        let reads = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&reads);
        let files = [
            ("Mid", reaching("Mid", "Deep")),
            ("Deep", reaching("Deep", "Deeper")),
        ];
        let source = move |name: &str| {
            seen.lock().unwrap().push(name.to_ascii_lowercase());
            if name.eq_ignore_ascii_case("Mid") && first_read.swap(false, Ordering::SeqCst) {
                reading.lock().unwrap().send(()).unwrap();
                gate.lock().unwrap().recv().unwrap();
            }
            files
                .iter()
                .find(|(file, _)| file.eq_ignore_ascii_case(name))
                .map(|(_, bytes)| bytes.clone())
        };
        let prefetch = Arc::new(ScriptPrefetch::new(source));
        let worker = {
            let prefetch = Arc::clone(&prefetch);
            std::thread::spawn(move || prefetch.read_ahead(["Mid"], SCRIPT_REACH))
        };
        started.recv().unwrap();

        let taken = prefetch.load("Mid");
        release.send(()).unwrap();
        worker.join().unwrap();

        assert!(taken.is_some());
        assert_eq!(prefetch.lock().waiting_bytes, 0);
        assert_eq!(*reads.lock().unwrap(), ["mid", "mid"]);
    }
}
