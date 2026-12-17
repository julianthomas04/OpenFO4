//! Which placed objects run a behavior graph, and the compiled graphs they share.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use super::model_index::model_key;
use super::rig_clips::RigClips;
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

/// What the objects of one model share: the compiled graph and the model's sequences.
#[derive(Clone)]
struct Shared {
    compiled: Arc<CompiledBehavior>,
    clips: RigClips,
}

/// The graph of `key` (project, model) with the model's clips, or `None` after reporting why the
/// graph cannot be loaded.
fn load_reporting(asset_root: &str, key: &(String, String), rig: &AnimationRig) -> Option<Shared> {
    match compile_project(asset_root, &key.0, rig) {
        Ok(compiled) => Some(Shared {
            compiled: Arc::new(compiled),
            clips: RigClips::new(rig, &key.1),
        }),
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

/// The objects' graph engagement: compiles each graph once per model and hands every object of
/// the model its own running instance over the shared graph and clips.
#[derive(Default)]
pub struct ObjectGraphs {
    asset_root: Option<String>,
    /// By project and model key; a graph that failed to load is remembered as `None`.
    shared: HashMap<(String, String), Option<Shared>>,
}

impl ObjectGraphs {
    /// No object engages a graph.
    pub fn disabled() -> Self {
        Self::default()
    }

    /// Graphs are read from the converted units below `asset_root`.
    pub fn new(asset_root: &str) -> Self {
        Self {
            asset_root: Some(asset_root.to_owned()),
            shared: HashMap::new(),
        }
    }

    /// The running graph of `project` (an index path, chosen by the allow-list) for an object of
    /// the model `model_path`, or `None` when the graph cannot be loaded (reported once; the
    /// object then keeps the clip-by-name path). `seed_key` seeds the graph's random choices.
    pub fn engage(
        &mut self,
        project: &str,
        model_path: &str,
        rig: &AnimationRig,
        seed_key: &str,
    ) -> Option<ObjectGraph> {
        let asset_root = self.asset_root.as_deref()?;
        let key = (project.to_owned(), model_key(model_path));
        let shared = if let Some(cached) = self.shared.get(&key) {
            cached.clone()
        } else {
            let loaded = load_reporting(asset_root, &key, rig);
            self.shared.insert(key, loaded.clone());
            loaded
        }?;
        let seed = xxhash_rust::xxh3::xxh3_64(seed_key.as_bytes());
        Some(ObjectGraph::new(
            shared.compiled,
            &mut shared.clips.clone(),
            seed,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::behavior::ClipSource;
    use crate::anim::object_graph::test_support::{
        POD_MODEL_KEY, POD_PROJECT, pod_rig, write_pod_unit,
    };

    fn graphs_over_pod_unit() -> (tempfile::TempDir, ObjectGraphs) {
        let root = tempfile::tempdir().unwrap();
        write_pod_unit(root.path());
        let graphs = ObjectGraphs::new(root.path().to_str().unwrap());
        (root, graphs)
    }

    #[test]
    fn a_graph_runs_from_the_converted_unit_whatever_the_folders_casing() {
        let (_root, mut graphs) = graphs_over_pod_unit();

        let graph = graphs
            .engage(POD_PROJECT, POD_MODEL_KEY, &pod_rig(), "ref")
            .unwrap();

        assert!(graph.graph_name().ends_with("Behavior.hkx"));
    }

    #[test]
    fn disabled_graphs_engage_nothing() {
        assert!(
            ObjectGraphs::disabled()
                .engage(POD_PROJECT, POD_MODEL_KEY, &pod_rig(), "ref")
                .is_none()
        );
    }

    #[test]
    fn a_missing_or_unusable_unit_leaves_the_object_on_its_clips_and_is_not_retried() {
        let root = tempfile::tempdir().unwrap();
        let mut graphs = ObjectGraphs::new(root.path().to_str().unwrap());

        assert!(
            graphs
                .engage(POD_PROJECT, POD_MODEL_KEY, &pod_rig(), "a")
                .is_none()
        );
        write_pod_unit(root.path());
        assert!(
            graphs
                .engage(POD_PROJECT, POD_MODEL_KEY, &pod_rig(), "b")
                .is_none()
        );
    }

    #[test]
    fn two_objects_of_one_model_share_the_compiled_graph_and_keep_their_own_state() {
        let (_root, mut graphs) = graphs_over_pod_unit();
        let rig = pod_rig();
        let mut first = graphs
            .engage(POD_PROJECT, POD_MODEL_KEY, &rig, "one")
            .unwrap();
        let mut second = graphs
            .engage(POD_PROJECT, POD_MODEL_KEY, &rig, "two")
            .unwrap();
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

    #[test]
    fn the_objects_of_one_model_bind_the_same_clips_instead_of_copying_them_each() {
        let (_root, mut graphs) = graphs_over_pod_unit();
        let rig = pod_rig();
        graphs
            .engage(POD_PROJECT, POD_MODEL_KEY, &rig, "one")
            .unwrap();
        let held_by = |graphs: &ObjectGraphs| {
            let shared = graphs.shared.values().next().unwrap().as_ref().unwrap();
            Arc::strong_count(&shared.clips.clone().clip("Stage1").unwrap().clip)
        };
        let after_one = held_by(&graphs);

        let _second = graphs
            .engage(POD_PROJECT, POD_MODEL_KEY, &rig, "two")
            .unwrap();

        assert_eq!(graphs.shared.len(), 1);
        assert_eq!(held_by(&graphs), after_one + 1);
    }
}
