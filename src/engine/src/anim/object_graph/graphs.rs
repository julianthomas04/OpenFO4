//! Which placed objects run a behavior graph, and the compiled graphs they share.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use super::model_index::model_key;
use super::rig_clips::RigClips;
use super::running::{EventsDifferOnlyInCase, ObjectGraph, ScriptEvents};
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
    #[error(transparent)]
    EventCase(#[from] EventsDifferOnlyInCase),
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

/// What the objects of one model share: the compiled graph, its events by a script's name and the
/// model's sequences.
#[derive(Clone)]
struct Shared {
    compiled: Arc<CompiledBehavior>,
    events: Arc<ScriptEvents>,
    clips: RigClips,
}

/// The graph of `key` (project, model) with the model's clips.
fn load(
    asset_root: &str,
    key: &(String, String),
    rig: &AnimationRig,
) -> Result<Shared, GraphLoadError> {
    let compiled = compile_project(asset_root, &key.0, rig)?;
    let events = ScriptEvents::new(compiled.names())?;
    Ok(Shared {
        compiled: Arc::new(compiled),
        events: Arc::new(events),
        clips: RigClips::new(rig, &key.1),
    })
}

/// Why an object whose model engages an allow-listed graph runs none: the graph cannot be loaded.
/// Nothing then moves the object: it never falls back to playing its clips by name.
#[derive(Clone, Debug, thiserror::Error)]
#[error("the graph cannot be loaded: {0}")]
pub struct GraphUnavailable(pub Arc<GraphLoadError>);

/// The objects' graph engagement: compiles each graph once per model and hands every object of
/// the model its own running instance over the shared graph and clips.
pub struct ObjectGraphs {
    asset_root: String,
    /// By project and model key; a graph that failed to load is remembered with the reason.
    shared: HashMap<(String, String), Result<Shared, Arc<GraphLoadError>>>,
    /// The projects whose dropped payloads were logged: a project is compiled once per model, and
    /// its payloads are the same for every model.
    payloads_logged: HashSet<String>,
}

impl ObjectGraphs {
    /// Graphs are read from the converted units below `asset_root`.
    pub fn new(asset_root: &str) -> Self {
        Self {
            asset_root: asset_root.to_owned(),
            shared: HashMap::new(),
            payloads_logged: HashSet::new(),
        }
    }

    /// The running graph of `project` (an index path, chosen by the allow-list) for an object of
    /// the model `model_path`, or why it has none. A graph is loaded once per model, also when
    /// loading failed. `seed_key` seeds the graph's random choices.
    pub fn engage(
        &mut self,
        project: &str,
        model_path: &str,
        rig: &AnimationRig,
        seed_key: &str,
    ) -> Result<ObjectGraph, GraphUnavailable> {
        let key = (project.to_owned(), model_key(model_path));
        let first_of_model = !self.shared.contains_key(&key);
        let shared = self
            .shared
            .entry(key)
            .or_insert_with_key(|key| load(&self.asset_root, key, rig).map_err(Arc::new))
            .clone()
            .map_err(GraphUnavailable)?;
        if self.payloads_logged.insert(project.to_owned()) {
            shared.compiled.log_dropped_payloads(project);
        }
        let seed = xxhash_rust::xxh3::xxh3_64(seed_key.as_bytes());
        let graph = ObjectGraph::new(
            shared.compiled,
            shared.events,
            &mut shared.clips.clone(),
            seed,
        );
        if first_of_model {
            graph
                .instance()
                .clip_report()
                .log(&format!("{project} on {}", model_key(model_path)));
        }
        Ok(graph)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::behavior::ClipSource;
    use crate::anim::behavior::tests::pod::pod_sequences;
    use crate::anim::object_graph::test_support::{
        POD_MODEL_KEY, POD_PROJECT, pod_rig, rig_of, write_pod_unit,
    };
    use crate::audio::test_support::SharedBuffer;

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
    fn a_missing_unit_is_unavailable_with_its_reason_for_every_object_and_is_not_retried() {
        let root = tempfile::tempdir().unwrap();
        let mut graphs = ObjectGraphs::new(root.path().to_str().unwrap());
        let mut reason_for = |seed_key: &str| match graphs.engage(
            POD_PROJECT,
            POD_MODEL_KEY,
            &pod_rig(),
            seed_key,
        ) {
            Err(GraphUnavailable(reason)) => reason.to_string(),
            Ok(_) => panic!("{seed_key} engaged a graph"),
        };

        let first = reason_for("a");
        write_pod_unit(root.path());
        let second = reason_for("b");

        assert!(first.contains("meshes"), "{first}");
        assert_eq!(first, second);
    }

    #[test]
    fn a_graph_with_two_events_differing_only_in_case_is_unavailable_naming_both() {
        let (root, mut graphs) = graphs_over_pod_unit();
        let behavior = root
            .path()
            .join("meshes/GenericBehaviors/StagesCycle/Behaviors/Behavior.behavior.json");
        let mut document: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&behavior).unwrap()).unwrap();
        document["events"]
            .as_array_mut()
            .unwrap()
            .push("stage2".into());
        std::fs::write(&behavior, document.to_string()).unwrap();

        let refused = graphs.engage(POD_PROJECT, POD_MODEL_KEY, &pod_rig(), "ref");

        assert!(
            matches!(&refused, Err(GraphUnavailable(reason))
                if matches!(**reason, GraphLoadError::EventCase(_))
                    && reason.to_string().contains("'Stage2' and 'stage2' differ only in case")),
            "{:?}",
            refused.err()
        );
    }

    /// Engages two objects of each of two models with the warnings captured; what was logged.
    fn warnings_engaging_two_objects_of(
        graphs: &mut ObjectGraphs,
        rig: &AnimationRig,
        models: [&str; 2],
    ) -> String {
        let log = SharedBuffer::default();
        let guard = log.capture("warn");
        for model in models {
            for object in ["one", "two"] {
                graphs.engage(POD_PROJECT, model, rig, object).unwrap();
            }
        }
        drop(guard);
        log.drain()
    }

    #[test]
    fn a_sequence_a_model_lacks_is_logged_once_for_all_objects_of_that_model() {
        let (_root, mut graphs) = graphs_over_pod_unit();
        let rig = rig_of(
            pod_sequences()
                .into_iter()
                .filter(|clip| clip.name() != "Stage2")
                .collect(),
        );

        let log = warnings_engaging_two_objects_of(
            &mut graphs,
            &rig,
            [POD_MODEL_KEY, r"meshes\Furniture\CryoPod\CryoPod00.glb"],
        );

        let lacking: Vec<&str> = log
            .lines()
            .filter(|line| line.contains("animation \"Stage2\" could not be resolved"))
            .collect();
        assert_eq!(lacking.len(), 2, "once per model: {log}");
        assert!(
            lacking[0].contains(&format!("{POD_PROJECT} on furniture/cryopod/cryopod02.nif")),
            "{log}"
        );
    }

    #[test]
    fn a_model_with_every_sequence_logs_no_clip_report() {
        let (_root, mut graphs) = graphs_over_pod_unit();

        let log = warnings_engaging_two_objects_of(
            &mut graphs,
            &pod_rig(),
            [POD_MODEL_KEY, POD_MODEL_KEY],
        );

        assert_eq!(log, "");
    }

    #[test]
    fn each_event_payload_kind_is_logged_once_per_project_with_its_count_and_an_example() {
        let (root, mut graphs) = graphs_over_pod_unit();
        let behavior = root
            .path()
            .join("meshes/GenericBehaviors/StagesCycle/Behaviors/Behavior.behavior.json");
        let mut document: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&behavior).unwrap()).unwrap();
        let mut loud = 0;
        for node in document["nodes"].as_array_mut().unwrap() {
            if let Some(events) = node["fields"]["enterNotifyEvents"].as_array_mut() {
                for event in events {
                    event["payload"] = "OBJLoopLP".into();
                    loud += 1;
                }
            }
        }
        assert_eq!(loud, 1, "the pod raises Entered on entering its open state");
        std::fs::write(&behavior, document.to_string()).unwrap();

        let log = warnings_engaging_two_objects_of(
            &mut graphs,
            &pod_rig(),
            [POD_MODEL_KEY, r"meshes\Furniture\CryoPod\CryoPod03.glb"],
        );

        assert_eq!(
            log.trim(),
            format!(
                "WARN behavior: {POD_PROJECT}: 1 payloads of the event 'Entered' are not delivered, e.g. 'OBJLoopLP'"
            )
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
