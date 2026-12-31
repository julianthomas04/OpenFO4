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

/// The converted behavior and character files of one actor unit (a folder below the meshes
/// folder, e.g. `Actors\Character\_1stPerson`), found by the names graphs and race data use:
/// relative to the unit (`Behaviors\X.hkx`) or to the meshes folder (`Actors\Unit\Behaviors\X.hkx`,
/// optionally with a leading `Meshes\`). Matching ignores case and the slash direction.
pub struct BehaviorFiles {
    meshes_dir: String,
    unit_dir: String,
    /// The unit's path below the meshes folder, normalized.
    unit_path: String,
    /// Converted files by normalized unit-relative name without extension.
    files: HashMap<String, PathBuf>,
    behaviors: HashMap<String, Arc<BehaviorFile>>,
    /// Names already reported as unusable, so each is logged once.
    reported: HashSet<String>,
    project: ProjectFile,
}

impl BehaviorFiles {
    /// Lists the converted files of the unit `unit_path` below `<asset_root>/meshes`.
    pub fn open(asset_root: &str, unit_path: &str) -> Result<Self, BehaviorFileError> {
        let meshes_dir = format!("{asset_root}/{MESHES_DIR}");
        let unit_dir = format!(
            "{meshes_dir}/{}",
            unit_path.replace('\\', "/").trim_matches('/')
        );
        let mut files = HashMap::new();
        for (folder, suffix) in CONVERTED_FOLDERS {
            let dir = Path::new(&unit_dir).join(folder);
            if !dir.is_dir() {
                return Err(BehaviorFileError::MissingFolder {
                    path: dir.display().to_string(),
                });
            }
            index_folder(Path::new(&unit_dir), &dir, suffix, &mut files)?;
        }
        let project = read_json(&project_path(Path::new(&unit_dir))?)?;
        Ok(Self {
            meshes_dir,
            unit_dir,
            unit_path: normalize_folder(unit_path),
            files,
            behaviors: HashMap::new(),
            reported: HashSet::new(),
            project,
        })
    }

    /// Also finds the behavior files of the unit `shared_unit_path` (below the meshes folder), which
    /// several units' race data name: only by names relative to the meshes folder, as the race
    /// data gives them. A behavior of the opened unit keeps its unit-relative name.
    pub fn include_shared_behaviors(
        &mut self,
        shared_unit_path: &str,
    ) -> Result<(), BehaviorFileError> {
        let (folder, suffix) = CONVERTED_FOLDERS[0];
        let dir = Path::new(&self.meshes_dir)
            .join(shared_unit_path.replace('\\', "/").trim_matches('/'))
            .join(folder);
        if !dir.is_dir() {
            return Err(BehaviorFileError::MissingFolder {
                path: dir.display().to_string(),
            });
        }
        index_folder(Path::new(&self.meshes_dir), &dir, suffix, &mut self.files)
    }

    /// The unit's project file: among others, what a transition effect's default event mode is.
    pub fn project(&self) -> &ProjectFile {
        &self.project
    }

    /// Unit-relative names (normalized, without extension) of the behaviors read so far.
    pub fn loaded(&self) -> impl Iterator<Item = &str> {
        self.behaviors.keys().map(String::as_str)
    }

    /// Unit-relative names of the behaviors a resolver request could not use.
    pub fn unusable(&self) -> impl Iterator<Item = &str> {
        self.reported.iter().map(String::as_str)
    }

    /// The character file `raw_name` names (e.g. `Characters\X.hkx`).
    pub fn character(&self, raw_name: &str) -> Result<CharacterFile, BehaviorFileError> {
        read_json(&self.path_of(raw_name)?)
    }

    /// The behavior file `raw_name` names, read once and shared afterwards.
    pub fn load_behavior(
        &mut self,
        raw_name: &str,
    ) -> Result<Arc<BehaviorFile>, BehaviorFileError> {
        let key = self.key_of(raw_name);
        if let Some(loaded) = self.behaviors.get(&key) {
            return Ok(Arc::clone(loaded));
        }
        let file = Arc::new(read_json::<BehaviorFile>(&self.path_of(raw_name)?)?);
        self.behaviors.insert(key, Arc::clone(&file));
        Ok(file)
    }

    fn path_of(&self, raw_name: &str) -> Result<PathBuf, BehaviorFileError> {
        self.files
            .get(&self.key_of(raw_name))
            .cloned()
            .ok_or_else(|| BehaviorFileError::NotFound {
                name: raw_name.to_owned(),
                unit: self.unit_dir.clone(),
            })
    }

    fn key_of(&self, raw_name: &str) -> String {
        let name = normalize(raw_name);
        let below_meshes = below_folder(&name, &MESHES_DIR.to_lowercase()).unwrap_or(&name);
        below_folder(below_meshes, &self.unit_path)
            .unwrap_or(below_meshes)
            .to_owned()
    }
}

impl BehaviorResolver for BehaviorFiles {
    fn behavior(&mut self, raw_behavior_name: &str) -> Option<Arc<BehaviorFile>> {
        match self.load_behavior(raw_behavior_name) {
            Ok(file) => Some(file),
            Err(error) => {
                if self.reported.insert(self.key_of(raw_behavior_name)) {
                    tracing::warn!("behavior '{raw_behavior_name}' is unusable: {error}");
                }
                None
            }
        }
    }

    fn identity(&self, raw_behavior_name: &str) -> String {
        format!("{}:{}", self.unit_path, self.key_of(raw_behavior_name))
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

/// Adds every file below `dir` ending in `suffix` (any case) to `files`, keyed by its path
/// relative to `unit_dir` without the suffix.
fn index_folder(
    unit_dir: &Path,
    dir: &Path,
    suffix: &str,
    files: &mut HashMap<String, PathBuf>,
) -> Result<(), BehaviorFileError> {
    let unlistable = |source| BehaviorFileError::Unlistable {
        path: dir.display().to_string(),
        source,
    };
    for entry in std::fs::read_dir(dir).map_err(unlistable)? {
        let path = entry.map_err(unlistable)?.path();
        if path.is_dir() {
            index_folder(unit_dir, &path, suffix, files)?;
            continue;
        }
        let Ok(relative) = path.strip_prefix(unit_dir) else {
            continue;
        };
        let relative = canonical(&relative.to_string_lossy());
        if let Some(stem) = relative.strip_suffix(suffix) {
            files.insert(stem.to_owned(), path);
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
            let file = files.behavior(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(file.file, "Behaviors/Sub/Walk.hkx");
        }
    }

    #[test]
    fn every_spelling_of_one_behavior_has_one_identity_and_units_keep_theirs_apart() {
        let root = unit();
        let files = open(&root);
        let identity = files.identity(r"Behaviors\Sub\Walk.hkx");
        for name in [
            r"behaviors/sub/walk.hkx",
            r"Actors\Unit\Behaviors\Sub\Walk.hkx",
            r"Meshes\Actors\Unit\Behaviors\Sub\Walk.hkx",
        ] {
            assert_eq!(files.identity(name), identity, "{name}");
        }
        assert_ne!(files.identity(r"Behaviors\Sub\Run.hkx"), identity);

        let other_unit = BehaviorFiles {
            unit_path: normalize_folder(r"Actors\Other"),
            ..open(&root)
        };
        assert_ne!(other_unit.identity(r"Behaviors\Sub\Walk.hkx"), identity);
    }

    #[test]
    fn a_behavior_is_read_once_and_shared() {
        let root = unit();
        let mut files = open(&root);
        let first = files.behavior(r"Behaviors\Sub\Walk.hkx").unwrap();
        let second = files
            .behavior(r"Actors\Unit\Behaviors\Sub\Walk.hkx")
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
            assert!(files.behavior(name).is_none());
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
        assert!(files.behavior(name).is_none(), "not before it is included");

        files.include_shared_behaviors(r"Actors\Shared").unwrap();

        assert_eq!(files.behavior(name).unwrap().file, "Behaviors/Furn.hkx");
        assert!(
            files.behavior(r"Behaviors\Furn.hkx").is_none(),
            "no unit-relative alias"
        );
        assert!(files.behavior(r"Behaviors\Sub\Walk.hkx").is_some());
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
        assert!(files.behavior(r"Behaviors\Broken.hkx").is_none());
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
