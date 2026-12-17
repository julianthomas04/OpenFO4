//! The installer's index from a model to the behavior graph projects its NIF names
//! (`meshes/behavior_graphs.json`).

use std::collections::HashMap;

use serde::Deserialize;

use crate::assets::layout::behavior_graph_index_path;

const SUPPORTED_VERSION: u32 = 1;
const MESHES_PREFIX: &str = "meshes/";
const MODEL_EXTENSION: &str = ".nif";
const CONVERTED_EXTENSION: &str = ".glb";

/// How the index keys a model, from the path a placed reference's model is known by (a record's
/// `.nif` path, or the `meshes\...glb` key built from it): lower case, `/` separated, below the
/// meshes folder, ending in `.nif`.
pub fn model_key(path: &str) -> String {
    let lower = path.trim().replace('\\', "/").to_lowercase();
    let below_meshes = lower.strip_prefix(MESHES_PREFIX).unwrap_or(&lower);
    let stem = [CONVERTED_EXTENSION, MODEL_EXTENSION]
        .iter()
        .find_map(|extension| below_meshes.strip_suffix(extension))
        .unwrap_or(below_meshes);
    format!("{stem}{MODEL_EXTENSION}")
}

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error(
        "the behavior graph index '{path}' does not exist; re-run the installer's animation conversion"
    )]
    Missing { path: String },
    #[error("the behavior graph index '{path}' cannot be read: {source}")]
    Unreadable {
        path: String,
        source: std::io::Error,
    },
    #[error("the behavior graph index '{path}' is malformed: {source}")]
    Malformed {
        path: String,
        source: serde_json::Error,
    },
    #[error(
        "the behavior graph index '{path}' has version {found}, the engine reads {SUPPORTED_VERSION}"
    )]
    UnsupportedVersion { path: String, found: u32 },
}

#[derive(Deserialize)]
struct IndexFile {
    version: u32,
    models: HashMap<String, Vec<String>>,
}

/// Model to graph project paths, as the installer wrote them.
#[derive(Debug, Default)]
pub struct ModelGraphIndex {
    models: HashMap<String, Vec<String>>,
}

impl ModelGraphIndex {
    pub fn load(asset_root: &str) -> Result<Self, IndexError> {
        let path = behavior_graph_index_path(asset_root);
        let text = std::fs::read_to_string(&path).map_err(|source| match source.kind() {
            std::io::ErrorKind::NotFound => IndexError::Missing { path: path.clone() },
            _ => IndexError::Unreadable {
                path: path.clone(),
                source,
            },
        })?;
        Self::parse(&text, &path)
    }

    fn parse(text: &str, path: &str) -> Result<Self, IndexError> {
        let file: IndexFile =
            serde_json::from_str(text).map_err(|source| IndexError::Malformed {
                path: path.to_owned(),
                source,
            })?;
        if file.version != SUPPORTED_VERSION {
            return Err(IndexError::UnsupportedVersion {
                path: path.to_owned(),
                found: file.version,
            });
        }
        Ok(Self::from_models(file.models))
    }

    /// An index of `models`, whose keys may be in any of the forms [`model_key`] accepts.
    pub fn from_models(models: impl IntoIterator<Item = (String, Vec<String>)>) -> Self {
        Self {
            models: models
                .into_iter()
                .map(|(model, projects)| (model_key(&model), projects))
                .collect(),
        }
    }

    /// The graph projects the model names, in the NIF's order; empty for a model without one.
    pub fn projects_of(&self, model_path: &str) -> &[String] {
        self.models
            .get(&model_key(model_path))
            .map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::types::glb_key::glb_key;

    #[test]
    fn a_record_path_and_the_key_of_its_converted_model_give_the_index_key() {
        let record_path = r"Furniture\CryoPod\CryoPod02.nif";
        let expected = "furniture/cryopod/cryopod02.nif";

        assert_eq!(model_key(record_path), expected);
        assert_eq!(model_key(&glb_key(record_path)), expected);
        assert_eq!(
            model_key("Meshes/Furniture/CryoPod/CryoPod02.NIF"),
            expected
        );
    }

    #[test]
    fn the_key_names_a_nif_below_the_meshes_folder_whatever_the_slashes_and_case() {
        assert_eq!(model_key(r"  MESHES\A\B.GLB "), "a/b.nif");
        assert_eq!(model_key("a/b"), "a/b.nif");
    }

    #[test]
    fn the_index_answers_for_any_form_of_the_model_path() {
        let index = ModelGraphIndex::from_models([(
            "furniture/cryopod/cryopod02.nif".to_owned(),
            vec!["genericbehaviors/stagescycle/stagescycle.hkx".to_owned()],
        )]);

        let projects = index.projects_of(&glb_key(r"Furniture\CryoPod\CryoPod02.nif"));

        assert_eq!(projects, ["genericbehaviors/stagescycle/stagescycle.hkx"]);
        assert_eq!(index.projects_of("props/crate.nif"), [] as [String; 0]);
    }

    #[test]
    fn the_installers_document_is_read() {
        let text = r#"{"version":1,"models":{"furniture/cryopod/cryopod02.nif":["genericbehaviors/stagescycle/stagescycle.hkx"]}}"#;

        let index = ModelGraphIndex::parse(text, "index.json").unwrap();

        assert_eq!(
            index.projects_of("furniture/cryopod/cryopod02.nif"),
            ["genericbehaviors/stagescycle/stagescycle.hkx"]
        );
    }

    #[test]
    fn a_missing_index_is_told_apart_from_a_malformed_or_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();

        assert!(matches!(
            ModelGraphIndex::load(root),
            Err(IndexError::Missing { .. })
        ));
        assert!(matches!(
            ModelGraphIndex::parse("{", "index.json"),
            Err(IndexError::Malformed { .. })
        ));
        assert!(matches!(
            ModelGraphIndex::parse(r#"{"version":2,"models":{}}"#, "index.json"),
            Err(IndexError::UnsupportedVersion { found: 2, .. })
        ));
    }
}
