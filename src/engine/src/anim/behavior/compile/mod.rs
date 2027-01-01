//! Builds a [`CompiledBehavior`] from converted behavior files: one node arena for the root graph
//! and every graph it references, global names, bone weight masks for the skeleton, and a report of
//! everything that cannot run as authored.

mod bindings;
mod nodes;
mod payloads;
mod scope;
mod variables;

use std::collections::HashMap;
use std::sync::Arc;

use super::clips::BehaviorResolver;
use super::format::{BehaviorFile, CharacterFile, EffectEventMode, ProjectFile, SCHEMA_VERSION};
use super::graph::{CompiledBehavior, Node, NodeId, NodeKind, Role};
use super::names::{MaskId, NameTable, NameTableBuilder, VariableId, VariableStore};
use super::report::{GraphReport, Issue, NodeLabel};
use crate::anim::pose_ops::BoneWeights;
use crate::anim::skeleton::Skeleton;
use payloads::PayloadTally;
use scope::GraphScope;

/// Referenced graphs nested deeper than this are treated as a reference cycle.
const MAX_REFERENCE_DEPTH: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    #[error("{file}: {issue}")]
    Unusable { file: String, issue: Issue },
}

/// Without a project, `eventMode: default` resolves like every installed FO4 project says:
/// ignore the events of the generator being left.
const FALLBACK_EVENT_MODE: EffectEventMode = EffectEventMode::IgnoreFromGenerator;

/// Compiles `root` (and, through `resolver`, every behavior it references) for `skeleton`.
/// The root must be opened in the resolver's own unit; otherwise use `compile_with_identity`.
/// `character` supplies the character properties and their bone weight arrays; `project` the
/// mode a transition effect's `eventMode: default` stands for.
pub fn compile(
    root: &BehaviorFile,
    character: Option<&CharacterFile>,
    project: Option<&ProjectFile>,
    skeleton: &Skeleton,
    resolver: &mut dyn BehaviorResolver,
) -> Result<CompiledBehavior, CompileError> {
    let identity = resolver.identity(None, &root.file);
    compile_with_identity(root, identity, character, project, skeleton, resolver)
}

pub(crate) fn compile_with_identity(
    root: &BehaviorFile,
    identity: String,
    character: Option<&CharacterFile>,
    project: Option<&ProjectFile>,
    skeleton: &Skeleton,
    resolver: &mut dyn BehaviorResolver,
) -> Result<CompiledBehavior, CompileError> {
    let default_event_mode = project
        .and_then(|project| project.default_event_mode)
        .filter(|mode| *mode != EffectEventMode::Default)
        .unwrap_or(FALLBACK_EVENT_MODE);
    let mut compiler = Compiler {
        default_event_mode,
        skeleton,
        resolver,
        names: NameTableBuilder::default(),
        nodes: Vec::new(),
        graph_files: Vec::new(),
        masks: Vec::new(),
        report: GraphReport::default(),
        payloads: PayloadTally::default(),
        stack: Vec::new(),
        character_arrays: HashMap::new(),
        declared_variables: Vec::new(),
    };
    if let Some(character) = character {
        if character.schema != SCHEMA_VERSION {
            return Err(CompileError::Unusable {
                file: character.file.clone(),
                issue: Issue::UnsupportedSchema {
                    found: character.schema,
                    expected: SCHEMA_VERSION,
                },
            });
        }
        compiler.declare_character(character);
    }
    compiler.finish(root, identity, Arc::new(skeleton.clone()))
}

/// Compiles a graph to swap into a running instance of `base`. Its names extend `names` (keeping
/// the ids already handed out), and new variables join `values` with their initial values.
/// `identity` is what `resolver` named `file` when it found it.
pub(super) fn compile_swapped(
    file: &BehaviorFile,
    identity: &str,
    base: &CompiledBehavior,
    names: &NameTable,
    values: &VariableStore,
    resolver: &mut dyn BehaviorResolver,
) -> Result<CompiledBehavior, CompileError> {
    let compiler = Compiler {
        default_event_mode: base.default_event_mode,
        skeleton: &base.skeleton,
        resolver,
        names: NameTableBuilder::resume(names.clone(), values),
        nodes: Vec::new(),
        graph_files: Vec::new(),
        masks: base.masks.clone(),
        report: GraphReport::default(),
        payloads: PayloadTally::default(),
        stack: Vec::new(),
        character_arrays: HashMap::new(),
        declared_variables: Vec::new(),
    };
    compiler.finish(file, identity.to_owned(), Arc::clone(&base.skeleton))
}

/// What a pointer character property may name.
#[derive(Clone, Copy, Debug)]
enum CharacterArray {
    BoneWeights(MaskId),
    BoneIndices,
}

struct Compiler<'a> {
    /// Replaces `eventMode: default` in transition effects.
    default_event_mode: EffectEventMode,
    skeleton: &'a Skeleton,
    resolver: &'a mut dyn BehaviorResolver,
    names: NameTableBuilder,
    nodes: Vec<Node>,
    graph_files: Vec<String>,
    masks: Vec<BoneWeights>,
    report: GraphReport,
    payloads: PayloadTally,
    /// The resolver's identities of the graphs being compiled, outermost first.
    stack: Vec<String>,
    character_arrays: HashMap<i32, CharacterArray>,
    /// Variables the compiled files declare, in declaration order, repeats included.
    declared_variables: Vec<VariableId>,
}

fn label(node: &super::format::RawNode) -> NodeLabel {
    NodeLabel {
        id: node.id,
        class: node.class.clone(),
        name: node.name.clone(),
    }
}

impl Compiler<'_> {
    fn finish(
        mut self,
        root: &BehaviorFile,
        root_identity: String,
        skeleton: Arc<Skeleton>,
    ) -> Result<CompiledBehavior, CompileError> {
        let root_id =
            self.compile_graph(root, root_identity)
                .map_err(|issue| CompileError::Unusable {
                    file: root.file.clone(),
                    issue,
                })?;
        let (names, initial_values) = self.names.finish();
        let mut declared_variables = self.declared_variables;
        declared_variables.sort_unstable();
        declared_variables.dedup();
        Ok(CompiledBehavior {
            nodes: self.nodes,
            graph_files: self.graph_files,
            root: root_id,
            names,
            initial_values,
            declared_variables,
            masks: self.masks,
            rest_pose: skeleton.rest_pose().to_vec(),
            skeleton,
            default_event_mode: self.default_event_mode,
            report: self.report,
            dropped_payloads: self.payloads.finish(),
        })
    }

    fn declare_character(&mut self, character: &CharacterFile) {
        for array in &character.bone_weight_arrays {
            let mask = self.mask(&character.file, None, &array.bone_weights);
            self.character_arrays
                .insert(array.id, CharacterArray::BoneWeights(mask));
        }
        for array in &character.bone_index_arrays {
            self.character_arrays
                .insert(array.id, CharacterArray::BoneIndices);
        }
        for variable in &character.variables {
            let initial = self.character_initial(character, variable);
            let (_, conflict) = self
                .names
                .declare_property(&variable.name, variable.ty, initial);
            if let Some(conflict) = conflict {
                self.report.push(
                    &character.file,
                    None,
                    Issue::TypeConflict {
                        kind: "character property",
                        name: variable.name.clone(),
                        declared: conflict.declared,
                        ty: variable.ty,
                    },
                );
            }
        }
    }

    /// Bone weights in skeleton order; bones missing from the skeleton are reported and dropped.
    fn mask(
        &mut self,
        file: &str,
        node: Option<&NodeLabel>,
        weights: &HashMap<String, f32>,
    ) -> MaskId {
        let mut joint_weights = vec![0.0; self.skeleton.len()];
        let mut bones: Vec<_> = weights.iter().collect();
        bones.sort_by(|a, b| a.0.cmp(b.0));
        for (bone, &weight) in bones {
            match self.skeleton.index_of(bone) {
                Some(joint) => joint_weights[joint as usize] = weight,
                None => self.report.push(
                    file,
                    node.cloned(),
                    Issue::UnknownBone { bone: bone.clone() },
                ),
            }
        }
        let id = MaskId(self.masks.len() as u32);
        self.masks.push(BoneWeights::new(joint_weights));
        id
    }

    /// Compiles one graph instance and returns its root node.
    fn compile_graph(&mut self, file: &BehaviorFile, identity: String) -> Result<NodeId, Issue> {
        if file.schema != SCHEMA_VERSION {
            return Err(Issue::UnsupportedSchema {
                found: file.schema,
                expected: SCHEMA_VERSION,
            });
        }
        if let Some((index, node)) = file
            .nodes
            .iter()
            .enumerate()
            .find(|(index, node)| usize::try_from(node.id).ok() != Some(*index))
        {
            return Err(Issue::MalformedNode {
                error: format!(
                    "node at index {index} has id {}; ids must be dense and ordered",
                    node.id
                ),
            });
        }
        let root_index = usize::try_from(file.root)
            .ok()
            .filter(|&root| root < file.nodes.len())
            .ok_or(Issue::BadRoot { root: file.root })?;

        let graph = self.graph_files.len();
        self.graph_files.push(file.file.clone());
        self.stack.push(identity);
        let base = self.nodes.len() as u32;
        self.nodes.extend(file.nodes.iter().map(|raw| Node {
            label: label(raw),
            graph,
            kind: NodeKind::Unsupported,
            params: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
        }));

        self.payloads.add_file(file);
        let mut scope = GraphScope::new(file, graph, base);
        self.compile_bone_weight_arrays(&mut scope);
        self.declare_graph_names(&mut scope);
        for raw in &file.nodes {
            let node = self.compile_node(&scope, raw);
            self.nodes[scope.global(raw.id).index()] = node;
        }
        self.validate_graph(&scope);
        self.stack.pop();
        self.check_acyclic(&scope)?;

        let root = scope.global(file.nodes[root_index].id);
        let role = self.nodes[root.index()].kind.role();
        if role != Role::Generator && role != Role::Any {
            return Err(Issue::BadRoot { root: file.root });
        }
        Ok(root)
    }

    /// Instantiates the referenced behavior; `None` (reported) when it cannot be used.
    fn compile_reference(
        &mut self,
        scope: &GraphScope<'_>,
        node: &NodeLabel,
        raw_name: &str,
    ) -> Option<NodeId> {
        let referrer = self.stack.last().map(String::as_str);
        let identity = self.resolver.identity(referrer, raw_name);
        let Some(file) = self.resolver.behavior(referrer, raw_name) else {
            self.report(
                scope,
                node,
                Issue::UnresolvedBehavior {
                    name: raw_name.to_owned(),
                },
            );
            return None;
        };
        if self.stack.contains(&identity) || self.stack.len() >= MAX_REFERENCE_DEPTH {
            self.report(
                scope,
                node,
                Issue::RecursiveBehavior {
                    name: raw_name.to_owned(),
                },
            );
            return None;
        }
        match self.compile_graph(&file, identity) {
            Ok(root) => Some(root),
            Err(issue) => {
                self.report.push(&file.file, None, issue);
                None
            }
        }
    }

    fn report(&mut self, scope: &GraphScope<'_>, node: &NodeLabel, issue: Issue) {
        self.report
            .push(&scope.file.file, Some(node.clone()), issue);
    }

    /// Reports references outside the file, to nodes of the wrong role, and to unknown states.
    fn validate_graph(&mut self, scope: &GraphScope<'_>) {
        let range = scope.base as usize..scope.base as usize + scope.file.nodes.len();
        for index in range {
            let node = &self.nodes[index];
            let mut issues = Vec::new();
            for (member, target, role) in node.kind.references() {
                let target_node = &self.nodes[target.index()];
                let actual = target_node.kind.role();
                if actual != role && actual != Role::Any {
                    issues.push(Issue::RoleMismatch {
                        member: member.to_owned(),
                        target: target_node.label.id,
                        class: target_node.label.class.clone(),
                        expected: role.describe(),
                    });
                }
            }
            if let NodeKind::StateMachine(machine) = &node.kind {
                issues.extend(self.unknown_target_states(machine));
            }
            let label = node.label.clone();
            for issue in issues {
                self.report(scope, &label, issue);
            }
        }
    }

    /// The interpreter recurses along node references, so a cycle (only possible in corrupt data)
    /// makes the graph unusable.
    fn check_acyclic(&self, scope: &GraphScope<'_>) -> Result<(), Issue> {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            New,
            OnPath,
            Done,
        }
        let base = scope.base as usize;
        let mut marks = vec![Mark::New; scope.file.nodes.len()];
        for start in 0..marks.len() {
            if marks[start] != Mark::New {
                continue;
            }
            let mut path = vec![(
                start,
                self.nodes[base + start].kind.references().into_iter(),
            )];
            marks[start] = Mark::OnPath;
            while let Some((node, children)) = path.last_mut() {
                let node = *node;
                if let Some((_, child, _)) = children.next() {
                    let Some(local) = child.index().checked_sub(base).filter(|&l| l < marks.len())
                    else {
                        continue;
                    };
                    match marks[local] {
                        Mark::OnPath => {
                            return Err(Issue::ReferenceCycle {
                                id: scope.file.nodes[local].id,
                            });
                        }
                        Mark::New => {
                            marks[local] = Mark::OnPath;
                            path.push((
                                local,
                                self.nodes[base + local].kind.references().into_iter(),
                            ));
                        }
                        Mark::Done => {}
                    }
                } else {
                    marks[node] = Mark::Done;
                    path.pop();
                }
            }
        }
        Ok(())
    }

    fn unknown_target_states(&self, machine: &super::graph::StateMachineNode) -> Vec<Issue> {
        let states: Vec<_> = machine
            .states
            .iter()
            .filter_map(|&id| match &self.nodes[id.index()].kind {
                NodeKind::State(state) => Some(state),
                _ => None,
            })
            .collect();
        let known = |state_id: i32| states.iter().any(|state| state.state_id == state_id);
        states
            .iter()
            .flat_map(|state| state.transitions.iter())
            .chain(&machine.wildcards)
            .filter(|transition| !known(transition.to_state_id))
            .map(|transition| Issue::UnknownState {
                state_id: transition.to_state_id,
            })
            .collect()
    }
}
