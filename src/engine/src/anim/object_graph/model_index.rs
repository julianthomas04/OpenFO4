//! The installer's index from a model to the behavior graph projects its NIF names
//! (`meshes/behavior_graphs.json`).

use std::collections::HashMap;

use serde::Deserialize;

use super::allow_list::allowed_project;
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
        "the behavior graph index lists the model '{model}' twice, as '{first}' and '{second}'"
    )]
    DuplicateModel {
        model: String,
        first: String,
        second: String,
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

/// Which models run a behavior graph, for a code path that either reads the installer's index or
/// never runs object graphs at all (the offline bakes), so that reading nothing is not mistaken
/// for an index that lists nothing.
#[derive(Debug)]
pub enum GraphModels {
    Indexed(ModelGraphIndex),
    NoObjectGraphs,
}

impl GraphModels {
    /// The install's index, reporting a missing or unusable one as [`ModelGraphIndex::load_or_report`] does.
    pub fn of_install(asset_root: &str) -> Self {
        Self::Indexed(ModelGraphIndex::load_or_report(asset_root))
    }

    /// The allow-listed graph project the model engages; none when this path runs no object graphs.
    pub fn engaged_project(&self, model_path: &str) -> Option<&str> {
        match self {
            Self::Indexed(index) => index.engaged_project(model_path),
            Self::NoObjectGraphs => None,
        }
    }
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
        Self::from_models(file.models)
    }

    /// The index at `asset_root`, or an empty one after reporting why there is none: no object
    /// then runs a graph and every object plays its clips by name.
    pub fn load_or_report(asset_root: &str) -> Self {
        Self::load(asset_root).unwrap_or_else(|error| {
            if matches!(error, IndexError::Missing { .. }) {
                tracing::warn!("object graphs: {error}");
            } else {
                tracing::error!("object graphs: {error}");
            }
            Self::default()
        })
    }

    /// An index of `models`, whose keys may be in any of the forms [`model_key`] accepts.
    ///
    /// # Errors
    /// Two keys name the same model once normalized.
    pub fn from_models(
        models: impl IntoIterator<Item = (String, Vec<String>)>,
    ) -> Result<Self, IndexError> {
        let mut keyed: HashMap<String, (String, Vec<String>)> = HashMap::new();
        for (model, projects) in models {
            let key = model_key(&model);
            if let Some((first, _)) = keyed.get(&key) {
                return Err(IndexError::DuplicateModel {
                    model: key,
                    first: first.clone(),
                    second: model,
                });
            }
            keyed.insert(key, (model, projects));
        }
        Ok(Self {
            models: keyed
                .into_iter()
                .map(|(key, (_, projects))| (key, projects))
                .collect(),
        })
    }

    /// The allow-listed graph project the model engages, if the model names one.
    pub fn engaged_project(&self, model_path: &str) -> Option<&str> {
        allowed_project(self.projects_of(model_path))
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
    use crate::anim::object_graph::test_support::UNLISTED_PROJECT;
    use crate::assets::types::glb_key::glb_key;

    impl ModelGraphIndex {
        /// Every model, by its index key, that engages `project`, in key order.
        pub(crate) fn models_engaging(&self, project: &str) -> Vec<&str> {
            let mut models: Vec<&str> = self
                .models
                .iter()
                .filter(|(_, projects)| allowed_project(projects) == Some(project))
                .map(|(model, _)| model.as_str())
                .collect();
            models.sort_unstable();
            models
        }
    }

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
        )])
        .unwrap();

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

    #[test]
    fn a_model_engages_the_allow_listed_project_it_names_and_none_for_another() {
        let index = ModelGraphIndex::from_models([
            (
                "furniture/cryopod/cryopod02.nif".to_owned(),
                vec!["genericbehaviors/stagescycle/stagescycle.hkx".to_owned()],
            ),
            (
                "magic/idleonload.nif".to_owned(),
                vec![UNLISTED_PROJECT.to_owned()],
            ),
        ])
        .unwrap();

        assert_eq!(
            index.engaged_project(&glb_key(r"Furniture\CryoPod\CryoPod02.nif")),
            Some("genericbehaviors/stagescycle/stagescycle.hkx")
        );
        assert_eq!(index.engaged_project("magic/idleonload.nif"), None);
        assert_eq!(index.engaged_project("props/crate.nif"), None);
    }

    #[test]
    fn a_path_without_object_graphs_engages_none_where_an_index_engages_its_model() {
        let index = ModelGraphIndex::from_models([(
            "furniture/cryopod/cryopod02.nif".to_owned(),
            vec!["genericbehaviors/stagescycle/stagescycle.hkx".to_owned()],
        )])
        .unwrap();
        let model = "furniture/cryopod/cryopod02.nif";

        assert_eq!(
            GraphModels::Indexed(index).engaged_project(model),
            Some("genericbehaviors/stagescycle/stagescycle.hkx")
        );
        assert_eq!(GraphModels::NoObjectGraphs.engaged_project(model), None);
    }

    #[test]
    fn the_models_engaging_a_project_are_those_whose_first_allowed_project_it_is() {
        let stages = "genericbehaviors/stagescycle/stagescycle.hkx";
        let index = ModelGraphIndex::from_models([
            ("b/pod.nif".to_owned(), vec![stages.to_owned()]),
            (
                "a/pod.nif".to_owned(),
                vec![UNLISTED_PROJECT.to_owned(), stages.to_owned()],
            ),
            ("c/crate.nif".to_owned(), vec![UNLISTED_PROJECT.to_owned()]),
        ])
        .unwrap();

        assert_eq!(index.models_engaging(stages), ["a/pod.nif", "b/pod.nif"]);
        assert_eq!(index.models_engaging(UNLISTED_PROJECT), Vec::<&str>::new());
    }

    #[test]
    fn two_keys_that_name_one_model_are_an_error_not_an_overwrite() {
        let result = ModelGraphIndex::from_models([
            ("Furniture/Pod.nif".to_owned(), vec!["a.hkx".to_owned()]),
            ("furniture\\pod.nif".to_owned(), vec!["b.hkx".to_owned()]),
        ]);

        assert!(matches!(
            result,
            Err(IndexError::DuplicateModel { ref model, ref first, ref second })
                if model == "furniture/pod.nif"
                    && first == "Furniture/Pod.nif"
                    && second == "furniture\\pod.nif"
        ));
        assert_eq!(
            result.unwrap_err().to_string(),
            r"the behavior graph index lists the model 'furniture/pod.nif' twice, as 'Furniture/Pod.nif' and 'furniture\pod.nif'"
        );
    }
}
