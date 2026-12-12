use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;

use super::clip_names::{below_folder, canonical, normalize, normalize_folder};
use crate::anim::behavior::BehaviorResolver;
use crate::anim::behavior::format::{BehaviorFile, CharacterFile};
use crate::assets::layout::MESHES_DIR;

/// The folders of a converted unit that hold behavior and character files, and the suffix the
/// converter gives each kind.
const CONVERTED_FOLDERS: [(&str, &str); 2] = [
    ("Behaviors", ".behavior.json"),
    ("Characters", ".character.json"),
];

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
    unit_dir: String,
    /// The unit's path below the meshes folder, normalized.
    unit_path: String,
    /// Converted files by normalized unit-relative name without extension.
    files: HashMap<String, PathBuf>,
    behaviors: HashMap<String, Arc<BehaviorFile>>,
    /// Names already reported as unusable, so each is logged once.
    reported: HashSet<String>,
}

impl BehaviorFiles {
    /// Lists the converted files of the unit `unit_path` below `<asset_root>/meshes`.
    pub fn open(asset_root: &str, unit_path: &str) -> Result<Self, BehaviorFileError> {
        let unit_dir = format!(
            "{asset_root}/{MESHES_DIR}/{}",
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
        Ok(Self {
            unit_dir,
            unit_path: normalize_folder(unit_path),
            files,
            behaviors: HashMap::new(),
            reported: HashSet::new(),
        })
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
    fn a_unit_without_converted_folders_is_reported() {
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            BehaviorFiles::open(root.path().to_str().unwrap(), UNIT),
            Err(BehaviorFileError::MissingFolder { .. })
        ));
    }
}
