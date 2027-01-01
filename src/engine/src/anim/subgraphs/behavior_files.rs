use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;

use super::clip_names::{below_folder, canonical, normalize, normalize_folder};
use crate::anim::behavior::BehaviorResolver;
use crate::anim::behavior::format::{BehaviorFile, CharacterFile, ProjectFile};
use crate::assets::layout::MESHES_DIR;

/// The folders of a converted unit that hold behavior and character files, and the suffix the
/// converter gives each kind.
const CONVERTED_FOLDERS: [(&str, &str); 2] = [
    ("Behaviors", ".behavior.json"),
    ("Characters", ".character.json"),
];
/// The suffix of the converted project file, which sits directly in the unit folder.
const PROJECT_SUFFIX: &str = ".project.json";

#[derive(Debug, thiserror::Error)]
pub enum BehaviorFileError {
    #[error("behavior folder '{path}' does not exist; re-run the installer's animation conversion")]
    MissingFolder { path: String },
    #[error("behavior folder '{path}' cannot be listed: {source}")]
    Unlistable {
        path: String,
        source: std::io::Error,
    },
    #[error(
        "'{name}' has no converted file in '{unit}'; re-run the installer's animation conversion"
    )]
    NotFound { name: String, unit: String },
    #[error(
        "referenced in '{referrer}', it names no converted file in unit '{unit}'; the installer's 'Havok behaviors' summary counts the behavior files it failed to convert"
    )]
    UnresolvedReference { referrer: String, unit: String },
    #[error(
        "unit '{unit}' has no converted project file; re-run the installer's animation conversion"
    )]
    NoProject { unit: String },
    #[error("unit '{unit}' has several project files: {files:?}")]
    SeveralProjects { unit: String, files: Vec<String> },
    #[error("'{path}' cannot be read: {source}")]
    Unreadable {
        path: String,
        source: std::io::Error,
    },
    #[error("'{path}' is malformed: {source}; re-run the installer's animation conversion")]
    Malformed {
        path: String,
        source: serde_json::Error,
    },
}

/// A unit whose converted files are listed.
struct ListedUnit {
    /// Its path below the meshes folder, as given (forward slashes).
    name: String,
    /// The same path, normalized.
    key: String,
}

impl ListedUnit {
    fn new(unit_path: &str) -> Self {
        Self {
            name: unit_path.replace('\\', "/").trim_matches('/').to_owned(),
            key: normalize_folder(unit_path),
        }
    }
}

/// A listed converted file.
struct ListedFile {
    path: PathBuf,
    /// Its path below the meshes folder, as the folder spells it.
    name: String,
    /// Its unit, an index into [`BehaviorFiles::units`].
    unit: usize,
}

/// The converted behavior and character files of one actor unit (a folder below the meshes
/// folder, e.g. `Actors\Character\_1stPerson`) and the behavior files of the shared units it
/// includes, found by the names graphs and race data use: relative to a unit (`Behaviors\X.hkx`)
/// or to the meshes folder (`Actors\Unit\Behaviors\X.hkx`, optionally with a leading `Meshes\`).
/// Matching ignores case and the slash direction.
///
/// A unit-relative name in a reference resolves in the unit of the file holding the reference,
/// because a shared unit's graphs, run by another unit's character, name the shared unit's own
/// files that way. Any other request's unit-relative name resolves in the opened unit.
pub struct BehaviorFiles {
    meshes_dir: String,
    unit_dir: String,
    /// The opened unit first, then each included shared unit.
    units: Vec<ListedUnit>,
    /// Converted files by normalized path below the meshes folder, without extension.
    files: HashMap<String, ListedFile>,
    behaviors: HashMap<String, Arc<BehaviorFile>>,
    /// Paths below the meshes folder of the behaviors a request could not use.
    reported: HashSet<String>,
    /// The misses already logged, by referring file and path, so each file's miss is logged once.
    warned: HashSet<(Option<String>, String)>,
    project: ProjectFile,
}

impl BehaviorFiles {
    /// Lists the converted files of the unit `unit_path` below `<asset_root>/meshes`.
    pub fn open(asset_root: &str, unit_path: &str) -> Result<Self, BehaviorFileError> {
        let meshes_dir = format!("{asset_root}/{MESHES_DIR}");
        let unit = ListedUnit::new(unit_path);
        let unit_dir = format!("{meshes_dir}/{}", unit.name);
        let mut files = HashMap::new();
        for (folder, suffix) in CONVERTED_FOLDERS {
            let dir = Path::new(&unit_dir).join(folder);
            if !dir.is_dir() {
                return Err(BehaviorFileError::MissingFolder {
                    path: dir.display().to_string(),
                });
            }
            index_folder(Path::new(&meshes_dir), &dir, suffix, 0, &mut files)?;
        }
        let project = read_json(&project_path(Path::new(&unit_dir))?)?;
        Ok(Self {
            meshes_dir,
            unit_dir,
            units: vec![unit],
            files,
            behaviors: HashMap::new(),
            reported: HashSet::new(),
            warned: HashSet::new(),
            project,
        })
    }

    /// Also finds the behavior files of the unit `shared_unit_path` (below the meshes folder), which
    /// several units' race data name: by names relative to the meshes folder, as the race data
    /// gives them, and by unit-relative names in the references its own files hold.
    pub fn include_shared_behaviors(
        &mut self,
        shared_unit_path: &str,
    ) -> Result<(), BehaviorFileError> {
        let (folder, suffix) = CONVERTED_FOLDERS[0];
        let unit = ListedUnit::new(shared_unit_path);
        let dir = Path::new(&self.meshes_dir).join(&unit.name).join(folder);
        if !dir.is_dir() {
            return Err(BehaviorFileError::MissingFolder {
                path: dir.display().to_string(),
            });
        }
        self.units.push(unit);
        index_folder(
            Path::new(&self.meshes_dir),
            &dir,
            suffix,
            self.units.len() - 1,
            &mut self.files,
        )
    }

    /// The unit's project file: among others, what a transition effect's default event mode is.
    pub fn project(&self) -> &ProjectFile {
        &self.project
    }

    /// Paths below the meshes folder (normalized, without extension) of the behaviors read so far.
    pub fn loaded(&self) -> impl Iterator<Item = &str> {
        self.behaviors.keys().map(String::as_str)
    }

    /// Paths below the meshes folder of the behaviors a resolver request could not use.
    pub fn unusable(&self) -> impl Iterator<Item = &str> {
        self.reported.iter().map(String::as_str)
    }

    /// The character file `raw_name` names (e.g. `Characters\X.hkx`).
    pub fn character(&self, raw_name: &str) -> Result<CharacterFile, BehaviorFileError> {
        read_json(&self.path_of(None, raw_name)?)
    }

    /// The behavior file `raw_name` names, read once and shared afterwards.
    pub fn load_behavior(
        &mut self,
        raw_name: &str,
    ) -> Result<Arc<BehaviorFile>, BehaviorFileError> {
        self.load(None, raw_name)
    }

    fn load(
        &mut self,
        referrer: Option<&str>,
        raw_name: &str,
    ) -> Result<Arc<BehaviorFile>, BehaviorFileError> {
        let key = self.key_of(referrer, raw_name);
        if let Some(loaded) = self.behaviors.get(&key) {
            return Ok(Arc::clone(loaded));
        }
        let file = Arc::new(read_json::<BehaviorFile>(
            &self.path_of(referrer, raw_name)?,
        )?);
        self.behaviors.insert(key, Arc::clone(&file));
        Ok(file)
    }

    fn path_of(
        &self,
        referrer: Option<&str>,
        raw_name: &str,
    ) -> Result<PathBuf, BehaviorFileError> {
        if let Some(file) = self.files.get(&self.key_of(referrer, raw_name)) {
            return Ok(file.path.clone());
        }
        Err(match referrer.and_then(|key| self.files.get(key)) {
            Some(referrer) => BehaviorFileError::UnresolvedReference {
                referrer: referrer.name.clone(),
                unit: self.units[referrer.unit].name.clone(),
            },
            None => BehaviorFileError::NotFound {
                name: raw_name.to_owned(),
                unit: self.unit_dir.clone(),
            },
        })
    }

    /// The normalized path below the meshes folder that `raw_name`, asked for by `referrer`, names.
    fn key_of(&self, referrer: Option<&str>, raw_name: &str) -> String {
        let name = normalize(raw_name);
        if let Some(below_meshes) = below_folder(&name, &MESHES_DIR.to_lowercase()) {
            return below_meshes.to_owned();
        }
        let unit_relative = CONVERTED_FOLDERS
            .iter()
            .any(|(folder, _)| below_folder(&name, &folder.to_lowercase()).is_some());
        if unit_relative {
            format!("{}/{name}", self.unit_of(referrer).key)
        } else {
            name
        }
    }

    /// The unit a unit-relative name of `referrer` resolves in: the referring file's own, or the
    /// opened unit for a request no listed file makes.
    fn unit_of(&self, referrer: Option<&str>) -> &ListedUnit {
        let unit = referrer
            .and_then(|key| self.files.get(key))
            .map_or(0, |file| file.unit);
        &self.units[unit]
    }
}

impl BehaviorResolver for BehaviorFiles {
    fn behavior(
        &mut self,
        referrer: Option<&str>,
        raw_behavior_name: &str,
    ) -> Option<Arc<BehaviorFile>> {
        match self.load(referrer, raw_behavior_name) {
            Ok(file) => Some(file),
            Err(error) => {
                let key = self.key_of(referrer, raw_behavior_name);
                if self
                    .warned
                    .insert((referrer.map(str::to_owned), key.clone()))
                {
                    tracing::warn!("behavior '{raw_behavior_name}' is unusable: {error}");
                }
                self.reported.insert(key);
                None
            }
        }
    }

    fn identity(&self, referrer: Option<&str>, raw_behavior_name: &str) -> String {
        self.key_of(referrer, raw_behavior_name)
    }
}

/// The one file directly in `unit_dir` ending in the project suffix (any case).
fn project_path(unit_dir: &Path) -> Result<PathBuf, BehaviorFileError> {
    let unit = || unit_dir.display().to_string();
    let unlistable = |source| BehaviorFileError::Unlistable {
        path: unit(),
        source,
    };
    let mut found = Vec::new();
    for entry in std::fs::read_dir(unit_dir).map_err(unlistable)? {
        let path = entry.map_err(unlistable)?.path();
        let is_project = path.file_name().is_some_and(|name| {
            name.to_string_lossy()
                .to_lowercase()
                .ends_with(PROJECT_SUFFIX)
        });
        if is_project && path.is_file() {
            found.push(path);
        }
    }
    match found.len() {
        0 => Err(BehaviorFileError::NoProject { unit: unit() }),
        1 => Ok(found.remove(0)),
        _ => Err(BehaviorFileError::SeveralProjects {
            unit: unit(),
            files: found
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
        }),
    }
}

/// Adds every file below `dir` ending in `suffix` (any case) to `files` as a file of `unit`, keyed
/// by its path relative to `meshes_dir` without the suffix.
fn index_folder(
    meshes_dir: &Path,
    dir: &Path,
    suffix: &str,
    unit: usize,
    files: &mut HashMap<String, ListedFile>,
) -> Result<(), BehaviorFileError> {
    let unlistable = |source| BehaviorFileError::Unlistable {
        path: dir.display().to_string(),
        source,
    };
    for entry in std::fs::read_dir(dir).map_err(unlistable)? {
        let path = entry.map_err(unlistable)?.path();
        if path.is_dir() {
            index_folder(meshes_dir, &path, suffix, unit, files)?;
            continue;
        }
        let Ok(relative) = path.strip_prefix(meshes_dir) else {
            continue;
        };
        let name = relative.to_string_lossy().replace('\\', "/");
        if let Some(stem) = canonical(&name).strip_suffix(suffix) {
            files.insert(stem.to_owned(), ListedFile { path, name, unit });
        }
    }
    Ok(())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, BehaviorFileError> {
    let display = || path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|source| BehaviorFileError::Unreadable {
        path: display(),
        source,
    })?;
    serde_json::from_str(&text).map_err(|source| BehaviorFileError::Malformed {
        path: display(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::behavior::format::EffectEventMode;
    use crate::anim::behavior::tests::{Graph, skeleton};
    use crate::anim::behavior::{CompiledBehavior, Issue, compile};
    use crate::audio::test_support::SharedBuffer;
    use serde_json::json;

    const UNIT: &str = r"Actors\Unit";

    fn behavior_json(file: &str) -> String {
        format!(
            r#"{{"schema":1,"file":"{file}","events":[],"variables":[],"characterProperties":[],"nodes":[],"root":-1}}"#
        )
    }

    /// A unit with a nested behavior, a malformed one and a character file.
    fn unit() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let unit = root.path().join("meshes/Actors/Unit");
        std::fs::create_dir_all(unit.join("Behaviors/Sub")).unwrap();
        std::fs::create_dir_all(unit.join("Characters")).unwrap();
        std::fs::write(
            unit.join("Behaviors/Sub/Walk.behavior.json"),
            behavior_json("Behaviors/Sub/Walk.hkx"),
        )
        .unwrap();
        std::fs::write(unit.join("Behaviors/Broken.behavior.json"), "{").unwrap();
        std::fs::write(
            unit.join("Unit.project.json"),
            r#"{"schema":1,"file":"Unit.hkx","characters":["Characters\\Body.hkx"],"behaviors":[],
                "defaultEventMode":"ignoreFromGenerator"}"#,
        )
        .unwrap();
        std::fs::write(
            unit.join("Characters/Body.character.json"),
            r#"{"schema":1,"file":"Characters/Body.hkx","name":"Body","rig":null,"behavior":"Behaviors\\Sub\\Walk.hkx",
                "variables":[],"boneWeightArrays":[],"boneIndexArrays":[],"animations":[]}"#,
        )
        .unwrap();
        root
    }

    fn open(root: &tempfile::TempDir) -> BehaviorFiles {
        BehaviorFiles::open(root.path().to_str().unwrap(), UNIT).unwrap()
    }

    #[test]
    fn unit_relative_and_meshes_relative_names_find_the_same_file() {
        let root = unit();
        let mut files = open(&root);
        for name in [
            r"Behaviors\Sub\Walk.hkx",
            r"actors\unit\behaviors\sub\walk.hkx",
            r"Meshes\Actors\Unit\Behaviors\Sub\Walk.hkx",
        ] {
            let file = files
                .behavior(None, name)
                .unwrap_or_else(|| panic!("{name}"));
            assert_eq!(file.file, "Behaviors/Sub/Walk.hkx");
        }
    }

    #[test]
    fn every_spelling_of_one_behavior_has_one_identity_and_units_keep_theirs_apart() {
        let root = unit();
        let files = open(&root);
        let identity = files.identity(None, r"Behaviors\Sub\Walk.hkx");
        for name in [
            r"behaviors/sub/walk.hkx",
            r"Actors\Unit\Behaviors\Sub\Walk.hkx",
            r"Meshes\Actors\Unit\Behaviors\Sub\Walk.hkx",
        ] {
            assert_eq!(files.identity(None, name), identity, "{name}");
        }
        assert_ne!(files.identity(None, r"Behaviors\Sub\Run.hkx"), identity);

        let other_unit = BehaviorFiles {
            units: vec![ListedUnit::new(r"Actors\Other")],
            ..open(&root)
        };
        assert_ne!(
            other_unit.identity(None, r"Behaviors\Sub\Walk.hkx"),
            identity
        );
    }

    #[test]
    fn a_behavior_is_read_once_and_shared() {
        let root = unit();
        let mut files = open(&root);
        let first = files.behavior(None, r"Behaviors\Sub\Walk.hkx").unwrap();
        let second = files
            .behavior(None, r"Actors\Unit\Behaviors\Sub\Walk.hkx")
            .unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn a_name_of_another_unit_or_a_missing_file_is_not_found() {
        let root = unit();
        let mut files = open(&root);
        for name in [r"Actors\Other\Behaviors\Sub\Walk.hkx", r"Behaviors\Run.hkx"] {
            assert!(matches!(
                files.load_behavior(name),
                Err(BehaviorFileError::NotFound { .. })
            ));
            assert!(files.behavior(None, name).is_none());
        }
    }

    #[test]
    fn the_behaviors_of_a_shared_unit_are_found_by_their_names_below_the_meshes_folder() {
        let root = unit();
        let shared = root.path().join("meshes/Actors/Shared/Behaviors");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(
            shared.join("Furn.behavior.json"),
            behavior_json("Behaviors/Furn.hkx"),
        )
        .unwrap();
        let name = r"Actors\Shared\Behaviors\Furn.hkx";
        let mut files = open(&root);
        assert!(
            files.behavior(None, name).is_none(),
            "not before it is included"
        );

        files.include_shared_behaviors(r"Actors\Shared").unwrap();

        assert_eq!(
            files.behavior(None, name).unwrap().file,
            "Behaviors/Furn.hkx"
        );
        assert!(
            files.behavior(None, r"Behaviors\Furn.hkx").is_none(),
            "no unit-relative alias in a request no shared file makes"
        );
        assert!(files.behavior(None, r"Behaviors\Sub\Walk.hkx").is_some());
    }

    const SHARED_FURN: &str = r"Actors\Shared\Behaviors\Furn.hkx";

    /// `unit()` with the shared unit `Actors\Shared` included: `Furn` and `Sit`, which only it
    /// holds, and its own `Sub\Walk`. Each of its files declares the event `shared`.
    fn with_a_shared_unit(root: &tempfile::TempDir) -> BehaviorFiles {
        let behaviors = root.path().join("meshes/Actors/Shared/Behaviors");
        std::fs::create_dir_all(behaviors.join("Sub")).unwrap();
        for name in ["Furn", "Sit", "Sub/Walk"] {
            let file = format!("Behaviors/{name}.hkx");
            let json = behavior_json(&file).replace(r#""events":[]"#, r#""events":["shared"]"#);
            std::fs::write(behaviors.join(format!("{name}.behavior.json")), json).unwrap();
        }
        let mut files = open(root);
        files.include_shared_behaviors(r"Actors\Shared").unwrap();
        files
    }

    #[test]
    fn a_reference_in_a_shared_behavior_resolves_in_the_shared_unit() {
        let root = unit();
        let mut files = with_a_shared_unit(&root);
        let furn = files.identity(None, SHARED_FURN);

        let sit = files.behavior(Some(&furn), r"Behaviors\Sit.hkx");

        assert_eq!(
            sit.expect("found in the shared unit").file,
            "Behaviors/Sit.hkx"
        );
    }

    #[test]
    fn a_reference_in_a_shared_behavior_ignores_the_running_units_file_of_the_same_name() {
        let root = unit();
        let mut files = with_a_shared_unit(&root);
        let furn = files.identity(None, SHARED_FURN);

        let walk = files
            .behavior(Some(&furn), r"Behaviors\Sub\Walk.hkx")
            .unwrap();

        assert_eq!(walk.events, ["shared"]);
    }

    #[test]
    fn a_reference_in_a_running_unit_behavior_resolves_in_the_running_unit() {
        let root = unit();
        let mut files = with_a_shared_unit(&root);
        let walk = files.identity(None, r"Behaviors\Sub\Walk.hkx");

        let found = files
            .behavior(Some(&walk), r"Behaviors\Sub\Walk.hkx")
            .unwrap();

        assert!(found.events.is_empty(), "the running unit's own file");
        assert!(files.behavior(Some(&walk), r"Behaviors\Sit.hkx").is_none());
    }

    #[test]
    fn one_name_referenced_from_two_units_has_two_identities() {
        let root = unit();
        let files = with_a_shared_unit(&root);
        let running_walk = files.identity(None, r"Behaviors\Sub\Walk.hkx");
        let furn = files.identity(None, SHARED_FURN);

        let from_running = files.identity(Some(&running_walk), r"Behaviors\Sub\Walk.hkx");
        let from_shared = files.identity(Some(&furn), r"Behaviors\Sub\Walk.hkx");

        assert_eq!(from_running, running_walk);
        assert_eq!(
            from_shared,
            files.identity(None, r"Actors\Shared\Behaviors\Sub\Walk.hkx")
        );
        assert_ne!(from_running, from_shared);
    }

    #[test]
    fn a_missing_reference_is_reported_once_with_its_referencing_file_and_unit() {
        let root = unit();
        let mut files = with_a_shared_unit(&root);
        let furn = files.identity(None, SHARED_FURN);
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        for _ in 0..2 {
            assert!(files.behavior(Some(&furn), r"Behaviors\Gone.hkx").is_none());
        }

        drop(guard);
        assert_eq!(
            log.drain().trim(),
            r"WARN behavior 'Behaviors\Gone.hkx' is unusable: referenced in 'Actors/Shared/Behaviors/Furn.behavior.json', it names no converted file in unit 'Actors/Shared'; the installer's 'Havok behaviors' summary counts the behavior files it failed to convert"
        );
    }

    #[test]
    fn a_reference_in_a_shared_behavior_misses_a_file_only_the_running_unit_holds() {
        let root = unit();
        std::fs::write(
            root.path()
                .join("meshes/Actors/Unit/Behaviors/Own.behavior.json"),
            behavior_json("Behaviors/Own.hkx"),
        )
        .unwrap();
        let mut files = with_a_shared_unit(&root);
        let furn = files.identity(None, SHARED_FURN);
        assert!(files.behavior(None, r"Behaviors\Own.hkx").is_some());
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        let own = files.behavior(Some(&furn), r"Behaviors\Own.hkx");

        drop(guard);
        assert!(own.is_none());
        assert!(
            log.drain()
                .contains("it names no converted file in unit 'Actors/Shared'")
        );
    }

    /// `Behaviors\Root.hkx` in the unit: a graph that is only a reference to `reference_name`.
    fn compile_a_root_that_references(
        root: &tempfile::TempDir,
        reference_name: &str,
    ) -> CompiledBehavior {
        let mut graph = Graph::new("Behaviors/Root.hkx");
        let reference = graph.node(
            "hkbBehaviorReferenceGenerator",
            Some("Reference"),
            json!({ "behaviorName": reference_name }),
        );
        std::fs::write(
            root.path()
                .join("meshes/Actors/Unit/Behaviors/Root.behavior.json"),
            graph.json(reference).to_string(),
        )
        .unwrap();
        let mut files = open(root);
        let root_graph = files.load_behavior(r"Behaviors\Root.hkx").unwrap();
        compile(&root_graph, None, None, &skeleton(), &mut files).unwrap()
    }

    #[test]
    fn a_missing_reference_in_the_root_graph_is_reported_with_the_root_file_and_unit() {
        let root = unit();
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        compile_a_root_that_references(&root, r"Behaviors\Gone.hkx");

        drop(guard);
        assert!(log.drain().contains(
            "referenced in 'Actors/Unit/Behaviors/Root.behavior.json', it names no converted file in unit 'Actors/Unit'"
        ));
    }

    #[test]
    fn a_missing_reference_logs_one_line_naming_the_reference_the_referrer_and_the_unit() {
        let root = unit();
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        let compiled = compile_a_root_that_references(&root, r"Behaviors\Gone.hkx");
        compiled.report().log("owner");

        drop(guard);
        let logged = log.drain();
        assert_eq!(logged.lines().count(), 1, "{logged}");
        for part in [
            r"Behaviors\Gone.hkx",
            "referenced in 'Actors/Unit/Behaviors/Root.behavior.json'",
            "in unit 'Actors/Unit'",
        ] {
            assert!(logged.contains(part), "{part} missing from {logged}");
        }
    }

    #[test]
    fn each_file_that_refers_to_a_missing_behavior_is_named_once() {
        let root = unit();
        for name in ["First", "Second"] {
            std::fs::write(
                root.path()
                    .join(format!("meshes/Actors/Unit/Behaviors/{name}.behavior.json")),
                behavior_json(&format!("Behaviors/{name}.hkx")),
            )
            .unwrap();
        }
        let mut files = open(&root);
        let first = files.identity(None, r"Behaviors\First.hkx");
        let second = files.identity(None, r"Behaviors\Second.hkx");
        let log = SharedBuffer::default();
        let guard = log.capture("warn");

        for referrer in [&first, &second, &first] {
            assert!(
                files
                    .behavior(Some(referrer), r"Behaviors\Gone.hkx")
                    .is_none()
            );
        }

        drop(guard);
        let logged = log.drain();
        let lines: Vec<_> = logged.lines().collect();
        assert_eq!(lines.len(), 2, "{logged}");
        assert!(lines[0].contains("referenced in 'Actors/Unit/Behaviors/First.behavior.json'"));
        assert!(lines[1].contains("referenced in 'Actors/Unit/Behaviors/Second.behavior.json'"));
    }

    #[test]
    fn a_root_graph_that_references_itself_is_refused_at_the_first_reference() {
        let root = unit();

        let compiled = compile_a_root_that_references(&root, r"Behaviors\Root.hkx");

        assert_eq!(compiled.graph_files(), ["Behaviors/Root.hkx"]);
        assert_eq!(
            compiled.report().entries()[0].issue,
            Issue::RecursiveBehavior {
                name: r"Behaviors\Root.hkx".to_owned()
            }
        );
    }

    #[test]
    fn a_shared_unit_without_a_behaviors_folder_is_reported() {
        let root = unit();
        assert!(matches!(
            open(&root).include_shared_behaviors(r"Actors\Nowhere"),
            Err(BehaviorFileError::MissingFolder { .. })
        ));
    }

    #[test]
    fn a_malformed_behavior_is_reported_as_malformed() {
        let root = unit();
        let mut files = open(&root);
        assert!(matches!(
            files.load_behavior(r"Behaviors\Broken.hkx"),
            Err(BehaviorFileError::Malformed { .. })
        ));
        assert!(files.behavior(None, r"Behaviors\Broken.hkx").is_none());
    }

    #[test]
    fn the_character_file_names_its_root_behavior() {
        let root = unit();
        let character = open(&root).character(r"Characters\Body.hkx").unwrap();
        assert_eq!(
            character.behavior.as_deref(),
            Some(r"Behaviors\Sub\Walk.hkx")
        );
    }

    #[test]
    fn the_units_project_file_is_read_with_the_folders() {
        let root = unit();
        assert_eq!(
            open(&root).project().default_event_mode,
            Some(EffectEventMode::IgnoreFromGenerator)
        );
    }

    #[test]
    fn a_unit_without_a_project_file_is_a_load_error() {
        let root = unit();
        std::fs::remove_file(root.path().join("meshes/Actors/Unit/Unit.project.json")).unwrap();
        assert!(matches!(
            BehaviorFiles::open(root.path().to_str().unwrap(), UNIT),
            Err(BehaviorFileError::NoProject { .. })
        ));
    }

    #[test]
    fn a_unit_with_two_project_files_is_a_load_error() {
        let root = unit();
        let unit_dir = root.path().join("meshes/Actors/Unit");
        std::fs::copy(
            unit_dir.join("Unit.project.json"),
            unit_dir.join("Other.project.json"),
        )
        .unwrap();
        assert!(matches!(
            BehaviorFiles::open(root.path().to_str().unwrap(), UNIT),
            Err(BehaviorFileError::SeveralProjects { .. })
        ));
    }

    #[test]
    fn a_unit_without_converted_folders_is_reported() {
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            BehaviorFiles::open(root.path().to_str().unwrap(), UNIT),
            Err(BehaviorFileError::MissingFolder { .. })
        ));
    }
}
