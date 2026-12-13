//! The compiled Papyrus scripts of the install, read from disk the first time the virtual machine
//! asks for a script name; the machine keeps what it read.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::layout::SCRIPTS_DIR;
use crate::papyrus::{LOG_TARGET, ScriptSource};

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
}
