//! Which placed objects run a behavior graph, and the compiled graphs they share.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use super::allow_list::allowed_project;
use super::model_index::{IndexError, ModelGraphIndex, model_key};
use super::running::ObjectGraph;
use crate::anim::behavior::{CompileError, CompiledBehavior, compile};
use crate::anim::rig::AnimationRig;
use crate::anim::subgraphs::{BehaviorFileError, BehaviorFiles};
use crate::assets::layout::MESHES_DIR;

#[derive(Debug, thiserror::Error)]
pub enum GraphLoadError {
    #[error("the graph unit folder '{folder}' does not exist below the meshes folder")]
    NoUnitFolder { folder: String },
    #[error("the graph unit folder '{folder}' cannot be listed: {source}")]
    Unlistable {
        folder: String,
        source: std::io::Error,
    },
    #[error(transparent)]
    Files(#[from] BehaviorFileError),
    #[error("project '{project}' names {count} characters; a graph unit has exactly one")]
    CharacterCount { project: String, count: usize },
    #[error("character '{character}' names no root behavior")]
    NoRootBehavior { character: String },
    #[error(transparent)]
    Compile(Box<CompileError>),
}

/// The folder below `meshes_dir` that `components` name, found without regard to case: the
/// converted folders keep the archive's spelling, the index does not.
fn resolve_folder(meshes_dir: &Path, components: &[&str]) -> Result<Vec<String>, GraphLoadError> {
    let missing = || GraphLoadError::NoUnitFolder {
        folder: components.join("/"),
    };
    let mut folder = meshes_dir.to_path_buf();
    let mut resolved = Vec::with_capacity(components.len());
    for wanted in components {
        let unlistable = |source| GraphLoadError::Unlistable {
            folder: folder.display().to_string(),
            source,
        };
        let mut found = None;
        for entry in std::fs::read_dir(&folder).map_err(unlistable)? {
            let entry = entry.map_err(unlistable)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case(wanted) && entry.path().is_dir() {
                found = Some(name);
                break;
            }
        }
        let name = found.ok_or_else(missing)?;
        folder.push(&name);
        resolved.push(name);
    }
    Ok(resolved)
}

/// Compiles the graph of `project` (an index path such as `a/b/c.hkx`) for `rig`'s skeleton from
/// the converted unit folder that holds the project file.
fn compile_project(
    asset_root: &str,
    project: &str,
    rig: &AnimationRig,
) -> Result<CompiledBehavior, GraphLoadError> {
    let folder: Vec<&str> = project
        .rsplit_once('/')
        .map_or(Vec::new(), |(folder, _)| folder.split('/').collect());
    let meshes_dir = format!("{asset_root}/{MESHES_DIR}");
    let unit = resolve_folder(Path::new(&meshes_dir), &folder)?.join("/");
    let mut files = BehaviorFiles::open(asset_root, &unit)?;
    let project_file = files.project().clone();
    let [character_name] = project_file.characters.as_slice() else {
        return Err(GraphLoadError::CharacterCount {
            project: project.to_owned(),
            count: project_file.characters.len(),
        });
    };
    let character = files.character(character_name)?;
    let root_name = character
        .behavior
        .clone()
        .ok_or_else(|| GraphLoadError::NoRootBehavior {
            character: character_name.clone(),
        })?;
    let root = files.load_behavior(&root_name)?;
    let compiled = compile(
        &root,
        Some(&character),
        Some(&project_file),
        &rig.asset.skeleton,
        &mut files,
    )
    .map_err(|error| GraphLoadError::Compile(Box::new(error)))?;
    compiled.report().log(project);
    Ok(compiled)
}

/// The graph of `key` (project, model), or `None` after reporting why it cannot be loaded.
fn load_reporting(
    asset_root: &str,
    key: &(String, String),
    rig: &AnimationRig,
) -> Option<Arc<CompiledBehavior>> {
    match compile_project(asset_root, &key.0, rig) {
        Ok(compiled) => Some(Arc::new(compiled)),
        Err(error) => {
            tracing::error!(
                "object graphs: {} cannot run {}: {error}; it plays its clips by name",
                key.1,
                key.0
            );
            None
        }
    }
}

struct Source {
    asset_root: String,
    index: ModelGraphIndex,
}

/// The objects' graph engagement: reads the install's index once, applies the allow-list and
/// compiles each graph once per model.
#[derive(Default)]
pub struct ObjectGraphs {
    source: Option<Source>,
    /// By project and model key; a graph that failed to load is remembered as `None`.
    compiled: HashMap<(String, String), Option<Arc<CompiledBehavior>>>,
}

impl ObjectGraphs {
    /// No object engages a graph.
    pub fn disabled() -> Self {
        Self::default()
    }

    /// Reads the index below `asset_root`. An index that is missing or unusable disables the
    /// engagement and is reported; every object then plays its clips by name, as before.
    pub fn open(asset_root: &str) -> Self {
        match ModelGraphIndex::load(asset_root) {
            Ok(index) => Self::with_index(asset_root, index),
            Err(error @ IndexError::Missing { .. }) => {
                tracing::warn!("object graphs: {error}; objects play their clips by name");
                Self::disabled()
            }
            Err(error) => {
                tracing::error!("object graphs: {error}; objects play their clips by name");
                Self::disabled()
            }
        }
    }

    pub fn with_index(asset_root: &str, index: ModelGraphIndex) -> Self {
        Self {
            source: Some(Source {
                asset_root: asset_root.to_owned(),
                index,
            }),
            compiled: HashMap::new(),
        }
    }

    /// The running graph for an object of the model `model_path`, or `None` when the model names
    /// no allow-listed graph or the graph cannot be loaded (reported once; the object then keeps
    /// the clip-by-name path). `seed_key` seeds the graph's random choices.
    pub fn engage(
        &mut self,
        model_path: &str,
        rig: &AnimationRig,
        seed_key: &str,
    ) -> Option<ObjectGraph> {
        let source = self.source.as_ref()?;
        let project = allowed_project(source.index.projects_of(model_path))?.to_owned();
        let key = (project, model_key(model_path));
        let compiled = if let Some(cached) = self.compiled.get(&key) {
            cached.clone()
        } else {
            let loaded = load_reporting(&source.asset_root, &key, rig);
            self.compiled.insert(key, loaded.clone());
            loaded
        }?;
        let seed = xxhash_rust::xxh3::xxh3_64(seed_key.as_bytes());
        Some(ObjectGraph::new(compiled, rig, seed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::object_graph::test_support::{
        POD_MODEL_KEY, POD_PROJECT, pod_index, pod_rig, write_pod_unit,
    };

    fn graphs_over(projects: &[&str]) -> (tempfile::TempDir, ObjectGraphs) {
        let root = tempfile::tempdir().unwrap();
        write_pod_unit(root.path());
        let graphs = ObjectGraphs::with_index(root.path().to_str().unwrap(), pod_index(projects));
        (root, graphs)
    }

    #[test]
    fn a_model_naming_an_allowed_graph_runs_it_from_the_converted_unit_whatever_the_folders_casing()
    {
        let (_root, mut graphs) = graphs_over(&[POD_PROJECT]);

        let graph = graphs.engage(POD_MODEL_KEY, &pod_rig(), "ref").unwrap();

        assert!(graph.graph_name().ends_with("Behavior.hkx"));
    }

    #[test]
    fn a_model_whose_graph_is_not_allowed_runs_none_although_the_index_names_it() {
        let (_root, mut graphs) = graphs_over(&["furniture/cryopod/cryopod01.hkx"]);

        assert!(graphs.engage(POD_MODEL_KEY, &pod_rig(), "ref").is_none());
    }

    #[test]
    fn a_model_the_index_does_not_list_runs_no_graph() {
        let (_root, mut graphs) = graphs_over(&[POD_PROJECT]);

        assert!(
            graphs
                .engage(r"meshes\Props\Crate.glb", &pod_rig(), "ref")
                .is_none()
        );
    }

    #[test]
    fn disabled_graphs_engage_nothing() {
        assert!(
            ObjectGraphs::disabled()
                .engage(POD_MODEL_KEY, &pod_rig(), "ref")
                .is_none()
        );
    }

    #[test]
    fn a_missing_or_unusable_unit_leaves_the_object_on_its_clips_and_is_not_retried() {
        let root = tempfile::tempdir().unwrap();
        let mut graphs =
            ObjectGraphs::with_index(root.path().to_str().unwrap(), pod_index(&[POD_PROJECT]));

        assert!(graphs.engage(POD_MODEL_KEY, &pod_rig(), "a").is_none());
        write_pod_unit(root.path());
        assert!(graphs.engage(POD_MODEL_KEY, &pod_rig(), "b").is_none());
    }

    #[test]
    fn open_without_an_index_engages_nothing() {
        let root = tempfile::tempdir().unwrap();

        let mut graphs = ObjectGraphs::open(root.path().to_str().unwrap());

        assert!(graphs.engage(POD_MODEL_KEY, &pod_rig(), "ref").is_none());
    }

    #[test]
    fn two_objects_of_one_model_share_the_compiled_graph_and_keep_their_own_state() {
        let (_root, mut graphs) = graphs_over(&[POD_PROJECT]);
        let rig = pod_rig();
        let mut first = graphs.engage(POD_MODEL_KEY, &rig, "one").unwrap();
        let mut second = graphs.engage(POD_MODEL_KEY, &rig, "two").unwrap();
        first.tick(0.0).unwrap();
        second.tick(0.0).unwrap();

        first.send_event("Stage2").unwrap();

        assert_eq!(first.state_path(), "stage2Transition");
        assert_eq!(second.state_path(), "stage1State");
        assert!(Arc::ptr_eq(
            first.instance().behavior(),
            second.instance().behavior()
        ));
    }
}
