use glam::{Mat3, Mat4, Vec3};

use crate::anim::gltf_import::read_inverse_binds;
use crate::anim::{AnimationAsset, ImportError, JointIndex, Skeleton, SkinData};
use crate::assets::types::mesh::{
    CpuMesh, cofactor_normal_matrix, handedness, node_world_matrices,
};
use crate::assets::types::model_extras::hidden_nodes;
use crate::rendering::frustum::Aabb;
use crate::rendering::skinning::skin_vertex::SkinVertex;
use crate::rendering::vertex::Vertex;

#[derive(Debug, thiserror::Error)]
pub enum SkinnedMeshError {
    #[error(transparent)]
    Gltf(#[from] gltf::Error),
    #[error("skin data: {0}")]
    SkinData(#[from] ImportError),
    #[error("file has no skinned primitives")]
    NoSkinnedPrimitives,
    #[error(
        "mesh node {0:?} has primitives but no skin, and no skeleton joint of that name to carry it"
    )]
    NodeWithoutSkin(String),
    #[error("skin {skin} joint {joint:?} is not a bone of the skeleton")]
    UnknownJoint { skin: usize, joint: String },
    #[error("primitive {primitive} of mesh node {node:?} lacks JOINTS_0 or WEIGHTS_0")]
    MissingSkinAttributes { node: String, primitive: usize },
    #[error(
        "vertex {vertex} of mesh node {node:?} uses joint slot {slot} but its skin has {joints} joints"
    )]
    JointOutOfRange {
        node: String,
        vertex: usize,
        slot: u16,
        joints: usize,
    },
    #[error(
        "vertex {vertex} of mesh node {node:?} has weights that do not sum to a positive number"
    )]
    UnweightedVertex { node: String, vertex: usize },
    #[error(
        "primitive {primitive} of mesh node {node:?} has {vertices} vertices but {skin_vertices} skin vertices"
    )]
    SkinVertexCountMismatch {
        node: String,
        primitive: usize,
        vertices: usize,
        skin_vertices: usize,
    },
    #[error("skinned mesh has no vertices, so it has no bounds")]
    NoVertices,
    #[error("rigid attachment has no visible mesh")]
    NoRigidPrimitives,
    #[error("mesh node {0:?} of a rigid attachment is skinned")]
    SkinnedNodeInRigidAttachment(String),
}

pub struct SkinnedPart {
    pub vertices: Vec<Vertex>,
    pub skin_vertices: Vec<SkinVertex>,
    pub indices: Vec<u32>,
    /// Encoded material name, read like the static meshes' `CpuMesh::texture_path`.
    pub material_name: Option<String>,
    /// Index into `SkinnedMesh::inverse_binds`.
    pub skin: usize,
    /// Name of the glTF node the part was read from; empty when the node has none.
    pub node: String,
}

pub struct SkinnedMesh {
    pub parts: Vec<SkinnedPart>,
    /// Per skin, the inverse bind matrix of every skeleton joint (identity for
    /// joints the skin does not use), so a palette is `model[j] * inverse_bind[j]`.
    pub inverse_binds: Vec<Vec<Mat4>>,
}

/// A node of a rigid model that sits somewhere other than where its file keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodePlacement<'a> {
    pub name: &'a str,
    /// The matrix the node takes in the joint's space, in place of its own and its parents'.
    pub to_joint: Mat4,
}

impl SkinnedMesh {
    /// Vertex joint indices are remapped from skin-local slots to skeleton joint
    /// indices by bone name. Mesh node transforms are ignored for skinned nodes,
    /// as glTF specifies: vertices are already in bind space. A mesh node
    /// without a skin is a rigid part riding the skeleton joint of its own name.
    pub fn load(path: &str, skeleton: &Skeleton) -> Result<Self, SkinnedMeshError> {
        let (document, buffers) = open_glb(path)?;
        let skins = AnimationAsset::from_document(&document, &buffers)?.skins;
        Self::build(&document, &buffers, &skins, skeleton)
    }

    /// A model whose skeleton is its own node hierarchy; the file is read once.
    pub fn load_with_skeleton(path: &str) -> Result<(Skeleton, Self), SkinnedMeshError> {
        let (document, buffers) = open_glb(path)?;
        let asset = AnimationAsset::from_document(&document, &buffers)?;
        let mesh = Self::build(&document, &buffers, &asset.skins, &asset.skeleton)?;
        Ok((asset.skeleton, mesh))
    }

    fn build(
        document: &gltf::Document,
        buffers: &[gltf::buffer::Data],
        skin_data: &[SkinData],
        skeleton: &Skeleton,
    ) -> Result<Self, SkinnedMeshError> {
        let joint_maps = skin_data
            .iter()
            .enumerate()
            .map(|(skin, data)| joint_map(skin, &data.joint_names, skeleton))
            .collect::<Result<Vec<_>, _>>()?;
        let mut inverse_binds: Vec<Vec<Mat4>> = skin_data
            .iter()
            .zip(&joint_maps)
            .map(|(data, map)| inverse_bind_by_joint(&data.inverse_bind, map, skeleton.len()))
            .collect();

        let mut parts = Vec::new();
        let mut rigid_skin = None;
        let hidden = hidden_nodes(document);
        for node in document.nodes().filter(|node| !hidden[node.index()]) {
            let Some(mesh) = node.mesh() else { continue };
            let node_name = node.name().unwrap_or("").to_owned();
            if let Some(skin) = node.skin() {
                let skin = skin.index();
                collect_node_parts(
                    &mesh,
                    &node_name,
                    skin,
                    &joint_maps[skin],
                    buffers,
                    &mut parts,
                )?;
            } else {
                let joint = Some(node_name.as_str())
                    .filter(|name| !name.is_empty())
                    .and_then(|name| skeleton.index_of(name))
                    .ok_or_else(|| SkinnedMeshError::NodeWithoutSkin(node_name.clone()))?;
                let skin = *rigid_skin.get_or_insert_with(|| {
                    inverse_binds.push(vec![Mat4::IDENTITY; skeleton.len()]);
                    inverse_binds.len() - 1
                });
                collect_rigid_parts(
                    &mesh,
                    RigidNode {
                        name: &node_name,
                        transform: Mat4::IDENTITY,
                        joint,
                        skin,
                    },
                    buffers,
                    &mut parts,
                );
            }
        }
        if parts.is_empty() {
            return Err(SkinnedMeshError::NoSkinnedPrimitives);
        }
        Ok(Self {
            parts,
            inverse_binds,
        })
    }

    /// A rigid model whose root rides `joint` of `skeleton`: every mesh node keeps its pose within
    /// the file and follows the joint fully, like a weapon in a hand. A mesh node at or below a
    /// node named like a bone that hangs below `joint` (a weapon's bolt or magazine) rides that
    /// bone instead: the animated bone takes the named node's place, as the clips give such bones
    /// the very local transforms the model's nodes have, so the mesh keeps its pose within that
    /// node and the skeleton's rest pose for the bone plays no part. `root_transform` places the file's root
    /// in the joint's space (identity for a model that is made for the joint; the placement of a
    /// part within an assembled weapon). A mesh node at or below a node named in `moved_nodes`
    /// (and not riding a bone) keeps its pose within that node, which takes the placement given
    /// instead of the file's: the root transform plays no part for it. Nodes the converter hides
    /// and the nodes named in `skipped_nodes` are left out with their subtrees.
    pub fn load_rigid_attached(
        path: &str,
        skeleton: &Skeleton,
        joint: JointIndex,
        root_transform: Mat4,
        skipped_nodes: &[&str],
        moved_nodes: &[NodePlacement<'_>],
    ) -> Result<Self, SkinnedMeshError> {
        let (document, buffers) = open_glb(path)?;
        let worlds = node_world_matrices(&document);
        let hidden = hidden_or_skipped_nodes(&document, skipped_nodes);
        let carriers = RigidCarriers::new(&document, skeleton, joint, moved_nodes);
        let mut parts = Vec::new();
        for node in document.nodes().filter(|node| !hidden[node.index()]) {
            let Some(mesh) = node.mesh() else { continue };
            let node_name = node.name().unwrap_or("");
            let (carrier, transform) = match carriers.of_node(&node) {
                Carrier::Bone(bone, carrier_node) => {
                    (bone, worlds[carrier_node].inverse() * worlds[node.index()])
                }
                Carrier::Moved(to_joint, moved_node) => (
                    joint,
                    to_joint * worlds[moved_node].inverse() * worlds[node.index()],
                ),
                Carrier::Joint => (joint, root_transform * worlds[node.index()]),
            };
            if node.skin().is_some() {
                return Err(SkinnedMeshError::SkinnedNodeInRigidAttachment(
                    node_name.to_owned(),
                ));
            }
            collect_rigid_parts(
                &mesh,
                RigidNode {
                    name: node_name,
                    transform,
                    joint: carrier,
                    skin: 0,
                },
                &buffers,
                &mut parts,
            );
        }
        if parts.is_empty() {
            return Err(SkinnedMeshError::NoRigidPrimitives);
        }
        Ok(Self {
            parts,
            inverse_binds: vec![vec![Mat4::IDENTITY; skeleton.len()]],
        })
    }

    /// Per skeleton joint, the largest bind-space distance to a vertex it
    /// influences; 0 for a joint no vertex uses.
    pub fn joint_reaches(&self) -> Vec<f32> {
        let joint_positions: Vec<Vec<Vec3>> = self
            .inverse_binds
            .iter()
            .map(|skin| {
                skin.iter()
                    .map(|inverse_bind| inverse_bind.inverse().w_axis.truncate())
                    .collect()
            })
            .collect();
        let mut reaches = vec![0.0_f32; self.inverse_binds.first().map_or(0, Vec::len)];
        for part in &self.parts {
            let positions = &joint_positions[part.skin];
            for (vertex, skin) in part.vertices.iter().zip(&part.skin_vertices) {
                let position = Vec3::from(vertex.position);
                for (&joint, weight) in skin.joints.iter().zip(skin.weights) {
                    if weight > 0.0 {
                        let reach = &mut reaches[joint as usize];
                        *reach = reach.max(position.distance(positions[joint as usize]));
                    }
                }
            }
        }
        reaches
    }

    pub fn bind_bounds(&self) -> Option<Aabb> {
        Aabb::from_points(
            self.parts
                .iter()
                .flat_map(|part| part.vertices.iter().map(|v| Vec3::from(v.position))),
        )
    }
}

fn open_glb(path: &str) -> Result<(gltf::Document, Vec<gltf::buffer::Data>), SkinnedMeshError> {
    let gltf = gltf::Gltf::open(path)?;
    let base = std::path::Path::new(path).parent();
    let buffers = gltf::import_buffers(&gltf.document, base, gltf.blob)?;
    Ok((gltf.document, buffers))
}

fn joint_map(
    skin: usize,
    joint_names: &[String],
    skeleton: &Skeleton,
) -> Result<Vec<JointIndex>, SkinnedMeshError> {
    joint_names
        .iter()
        .map(|name| {
            skeleton
                .index_of(name)
                .ok_or_else(|| SkinnedMeshError::UnknownJoint {
                    skin,
                    joint: name.clone(),
                })
        })
        .collect()
}

fn inverse_bind_by_joint(
    inverse_bind: &[Mat4],
    joint_map: &[JointIndex],
    joint_count: usize,
) -> Vec<Mat4> {
    let mut by_joint = vec![Mat4::IDENTITY; joint_count];
    for (&joint, &matrix) in joint_map.iter().zip(inverse_bind) {
        by_joint[joint as usize] = matrix;
    }
    by_joint
}

fn collect_node_parts(
    mesh: &gltf::Mesh,
    node_name: &str,
    skin: usize,
    joint_map: &[JointIndex],
    buffers: &[gltf::buffer::Data],
    out: &mut Vec<SkinnedPart>,
) -> Result<(), SkinnedMeshError> {
    for primitive in mesh.primitives() {
        let Some((cpu, skin_vertices)) =
            read_skinned_primitive(&primitive, node_name, joint_map, buffers)?
        else {
            continue;
        };
        out.push(SkinnedPart {
            vertices: cpu.vertices,
            skin_vertices,
            indices: cpu.indices,
            material_name: cpu.texture_path,
            skin,
            node: node_name.to_owned(),
        });
    }
    Ok(())
}

/// What places a mesh node of a rigid model.
enum Carrier {
    /// The bone named like the node `usize` (the mesh node or an ancestor).
    Bone(JointIndex, usize),
    /// The placement given for the node `usize` (the mesh node or an ancestor).
    Moved(Mat4, usize),
    /// The attach joint with the model's root transform.
    Joint,
}

/// How a rigid model's nodes are carried: by the bones below the attach joint that the nodes are
/// named after, by a placement given for the node, or by the attach joint.
struct RigidCarriers {
    /// Node index to its parent node index.
    parent: Vec<Option<usize>>,
    /// Node index to its name's bone below the attach joint.
    bone: Vec<Option<JointIndex>>,
    /// Node index to the placement given for its name.
    moved: Vec<Option<Mat4>>,
}

impl RigidCarriers {
    fn new(
        document: &gltf::Document,
        skeleton: &Skeleton,
        attach: JointIndex,
        moved_nodes: &[NodePlacement<'_>],
    ) -> Self {
        let mut parent = vec![None; document.nodes().len()];
        for node in document.nodes() {
            for child in node.children() {
                parent[child.index()] = Some(node.index());
            }
        }
        let bone = document
            .nodes()
            .map(|node| {
                node.name()
                    .and_then(|name| skeleton.index_of(name))
                    .filter(|&bone| is_below(skeleton, bone, attach))
            })
            .collect();
        let moved = document
            .nodes()
            .map(|node| {
                let name = node.name()?;
                moved_nodes
                    .iter()
                    .find(|moved| moved.name == name)
                    .map(|moved| moved.to_joint)
            })
            .collect();
        Self {
            parent,
            bone,
            moved,
        }
    }

    /// What carries `node`: the nearest of it and its ancestors that is named after a bone or has
    /// a placement given.
    fn of_node(&self, node: &gltf::Node) -> Carrier {
        let mut at = Some(node.index());
        while let Some(index) = at {
            if let Some(bone) = self.bone[index] {
                return Carrier::Bone(bone, index);
            }
            if let Some(to_joint) = self.moved[index] {
                return Carrier::Moved(to_joint, index);
            }
            at = self.parent[index];
        }
        Carrier::Joint
    }
}

/// Whether `bone` is a strict descendant of `ancestor` in `skeleton`.
fn is_below(skeleton: &Skeleton, bone: JointIndex, ancestor: JointIndex) -> bool {
    let mut at = skeleton.parents()[usize::from(bone)];
    while let Some(parent) = at {
        if parent == ancestor {
            return true;
        }
        at = skeleton.parents()[usize::from(parent)];
    }
    false
}

/// An unskinned mesh node riding one joint.
#[derive(Clone, Copy)]
struct RigidNode<'a> {
    name: &'a str,
    /// Node space to the space the joint carries.
    transform: Mat4,
    joint: JointIndex,
    skin: usize,
}

/// Primitives of an unskinned node, moved by its transform and fully weighted to its joint.
fn collect_rigid_parts(
    mesh: &gltf::Mesh,
    node: RigidNode<'_>,
    buffers: &[gltf::buffer::Data],
    out: &mut Vec<SkinnedPart>,
) {
    for primitive in mesh.primitives() {
        let Some(cpu) = CpuMesh::from_primitive(&primitive, buffers, node.transform) else {
            continue;
        };
        let skin_vertices = vec![
            SkinVertex {
                joints: [node.joint, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0]
            };
            cpu.vertices.len()
        ];
        out.push(SkinnedPart {
            vertices: cpu.vertices,
            skin_vertices,
            indices: cpu.indices,
            material_name: cpu.texture_path,
            skin: node.skin,
            node: node.name.to_owned(),
        });
    }
}

/// Per node index: hidden by the converter (see `hidden_nodes`), or named in `skipped` or below
/// such a node.
fn hidden_or_skipped_nodes(document: &gltf::Document, skipped: &[&str]) -> Vec<bool> {
    fn skip_subtree(node: &gltf::Node, hidden: &mut [bool]) {
        hidden[node.index()] = true;
        for child in node.children() {
            skip_subtree(&child, hidden);
        }
    }

    let mut hidden = hidden_nodes(document);
    for node in document
        .nodes()
        .filter(|node| node.name().is_some_and(|name| skipped.contains(&name)))
    {
        skip_subtree(&node, &mut hidden);
    }
    hidden
}

/// `None` for a primitive without positions.
fn read_skinned_primitive(
    primitive: &gltf::Primitive,
    node_name: &str,
    joint_map: &[JointIndex],
    buffers: &[gltf::buffer::Data],
) -> Result<Option<(CpuMesh, Vec<SkinVertex>)>, SkinnedMeshError> {
    let Some(cpu) = CpuMesh::from_primitive(primitive, buffers, Mat4::IDENTITY) else {
        return Ok(None);
    };
    let skin_vertices = read_skin_vertices(primitive, node_name, joint_map, buffers)?;
    if skin_vertices.len() != cpu.vertices.len() {
        return Err(SkinnedMeshError::SkinVertexCountMismatch {
            node: node_name.to_owned(),
            primitive: primitive.index(),
            vertices: cpu.vertices.len(),
            skin_vertices: skin_vertices.len(),
        });
    }
    Ok(Some((cpu, skin_vertices)))
}

/// A skin's `node_world * inverse_bind` palette at the file's rest node pose,
/// so a prop authored posed (node pose != bind pose) draws in its node pose.
/// The skinned node's own transform is ignored, as glTF specifies.
pub(crate) struct RestPose {
    palette: Vec<Mat4>,
    slots: Vec<JointIndex>,
}

impl RestPose {
    pub(crate) fn new(
        skin: &gltf::Skin,
        buffers: &[gltf::buffer::Data],
        node_worlds: &[Mat4],
    ) -> Result<Self, SkinnedMeshError> {
        let inverse_binds = read_inverse_binds(skin, buffers)?;
        let palette: Vec<Mat4> = skin
            .joints()
            .zip(&inverse_binds)
            .map(|(joint, &inverse_bind)| node_worlds[joint.index()] * inverse_bind)
            .collect();
        let slots = (0..palette.len() as JointIndex).collect();
        Ok(Self { palette, slots })
    }

    /// `None` for a primitive without positions.
    pub(crate) fn skin_primitive(
        &self,
        primitive: &gltf::Primitive,
        node_name: &str,
        buffers: &[gltf::buffer::Data],
    ) -> Result<Option<CpuMesh>, SkinnedMeshError> {
        let Some((mut cpu, skin_vertices)) =
            read_skinned_primitive(primitive, node_name, &self.slots, buffers)?
        else {
            return Ok(None);
        };
        for (vertex, skin_vertex) in cpu.vertices.iter_mut().zip(&skin_vertices) {
            skin_vertex_in_place(vertex, skin_vertex, &self.palette);
        }
        Ok(Some(cpu))
    }
}

/// Linear blend skinning of one vertex; weights are already normalized and
/// zero-weight lanes are skipped.
fn skin_vertex_in_place(vertex: &mut Vertex, skin: &SkinVertex, palette: &[Mat4]) {
    let blended = skin
        .joints
        .iter()
        .zip(skin.weights)
        .filter(|&(_, weight)| weight > 0.0)
        .fold(Mat4::ZERO, |sum, (&joint, weight)| {
            sum + palette[joint as usize] * weight
        });
    let linear = Mat3::from_mat4(blended);
    let position = blended.transform_point3(Vec3::from(vertex.position));
    let normal = (cofactor_normal_matrix(linear) * Vec3::from(vertex.normal)).normalize_or_zero();
    let tangent = (linear * Vec3::new(vertex.tangent[0], vertex.tangent[1], vertex.tangent[2]))
        .normalize_or_zero();
    vertex.position = position.to_array();
    vertex.normal = normal.to_array();
    vertex.tangent = [
        tangent.x,
        tangent.y,
        tangent.z,
        vertex.tangent[3] * handedness(linear),
    ];
}

fn read_skin_vertices(
    primitive: &gltf::Primitive,
    node_name: &str,
    joint_map: &[JointIndex],
    buffers: &[gltf::buffer::Data],
) -> Result<Vec<SkinVertex>, SkinnedMeshError> {
    let reader = primitive.reader(|b| Some(&buffers[b.index()]));
    let (Some(joints), Some(weights)) = (reader.read_joints(0), reader.read_weights(0)) else {
        return Err(SkinnedMeshError::MissingSkinAttributes {
            node: node_name.to_owned(),
            primitive: primitive.index(),
        });
    };

    joints
        .into_u16()
        .zip(weights.into_f32())
        .enumerate()
        .map(|(vertex, (slots, weights))| {
            let sum: f32 = weights.iter().sum();
            if !(sum.is_finite() && sum > 0.0) {
                return Err(SkinnedMeshError::UnweightedVertex {
                    node: node_name.to_owned(),
                    vertex,
                });
            }
            let mut joints = [0; 4];
            let mut normalized = [0.0; 4];
            for (lane, (&slot, &weight)) in slots.iter().zip(&weights).enumerate() {
                if weight <= 0.0 {
                    continue;
                }
                joints[lane] = *joint_map.get(slot as usize).ok_or_else(|| {
                    SkinnedMeshError::JointOutOfRange {
                        node: node_name.to_owned(),
                        vertex,
                        slot,
                        joints: joint_map.len(),
                    }
                })?;
                normalized[lane] = weight / sum;
            }
            Ok(SkinVertex {
                joints,
                weights: normalized,
            })
        })
        .collect()
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the loader writes the rigid weights as exact literals"
)]
mod tests {
    use super::*;
    use crate::anim::character_assets::load_skeleton;
    use crate::rendering::skinning::test_fixtures::{rigid_glb, skeleton_glb, skinned_glb, write};

    const CARRIER_NODES: &str =
        r#"{"name":"Root","children":[1]},{"name":"Hand","translation":[0,5,0]}"#;
    const HAND: JointIndex = 1;

    struct Files {
        dir: tempfile::TempDir,
        skeleton: Skeleton,
    }

    fn files() -> Files {
        let dir = tempfile::tempdir().unwrap();
        let skeleton =
            load_skeleton(&write(&dir, "skeleton.glb", &skeleton_glb(CARRIER_NODES))).unwrap();
        Files { dir, skeleton }
    }

    fn load(files: &Files, nodes: &str, skipped: &[&str]) -> Result<SkinnedMesh, SkinnedMeshError> {
        let path = write(&files.dir, "attachment.glb", &rigid_glb(nodes));
        SkinnedMesh::load_rigid_attached(&path, &files.skeleton, HAND, Mat4::IDENTITY, skipped, &[])
    }

    fn positions(part: &SkinnedPart) -> Vec<Vec3> {
        part.vertices
            .iter()
            .map(|vertex| Vec3::from(vertex.position))
            .collect()
    }

    #[test]
    fn every_mesh_node_keeps_its_pose_in_the_file_and_rides_the_joint_fully() {
        let files = files();
        let mesh = load(
            &files,
            r#"{"name":"Root","children":[1],"translation":[0,0,1]},
               {"name":"Knob","children":[2],"translation":[2,0,0]},
               {"name":"Knob:0","mesh":0,"scale":[2,2,2]}"#,
            &[],
        )
        .unwrap();

        assert_eq!(mesh.parts.len(), 1);
        let part = &mesh.parts[0];
        assert_eq!(part.node, "Knob:0");
        assert_eq!(
            positions(part),
            [
                Vec3::new(2.0, 0.0, 1.0),
                Vec3::new(4.0, 0.0, 1.0),
                Vec3::new(2.0, 2.0, 1.0)
            ]
        );
        assert!(
            part.skin_vertices
                .iter()
                .all(|skin| { skin.joints[0] == HAND && skin.weights == [1.0, 0.0, 0.0, 0.0] })
        );
        assert_eq!(
            mesh.inverse_binds,
            [vec![Mat4::IDENTITY; files.skeleton.len()]],
            "the joint carries the model's root as it is"
        );
    }

    #[test]
    fn a_node_named_like_a_bone_below_the_joint_rides_that_bone_in_the_nodes_own_space() {
        let dir = tempfile::tempdir().unwrap();
        let skeleton = load_skeleton(&write(
            &dir,
            "skeleton.glb",
            &skeleton_glb(
                r#"{"name":"Root","children":[1]},
                   {"name":"Hand","translation":[0,5,0],"children":[2]},
                   {"name":"Bolt","translation":[7,0,0],"rotation":[0,0,1,0]}"#,
            ),
        ))
        .unwrap();
        let bolt = skeleton.index_of("Bolt").unwrap();
        let path = write(
            &dir,
            "attachment.glb",
            &rigid_glb(
                r#"{"name":"Root","children":[1,3]},
                   {"name":"Bolt","children":[2],"translation":[1,0,0]},
                   {"name":"Slide:0","mesh":0,"translation":[0,2,0]},
                   {"name":"Body:0","mesh":0}"#,
            ),
        );
        let root_transform = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));

        let mesh =
            SkinnedMesh::load_rigid_attached(&path, &skeleton, HAND, root_transform, &[], &[])
                .unwrap();

        let ridden: Vec<(&str, JointIndex)> = mesh
            .parts
            .iter()
            .map(|part| (part.node.as_str(), part.skin_vertices[0].joints[0]))
            .collect();
        assert_eq!(ridden, [("Slide:0", bolt), ("Body:0", HAND)]);
        let up = Vec3::new(0.0, 2.0, 0.0);
        assert_eq!(
            positions(&mesh.parts[0]),
            [up, Vec3::X + up, Vec3::Y + up],
            "the animated bone takes the named node's place, so the mesh keeps its offset below \
             that node whatever rest pose the skeleton gives the bone"
        );
        let placed = Vec3::new(10.0, 0.0, 0.0);
        assert_eq!(
            positions(&mesh.parts[1]),
            [placed, Vec3::X + placed, Vec3::Y + placed],
            "the unnamed node stays where the file and the root transform put it in the joint's space"
        );
    }

    #[test]
    fn a_moved_node_takes_its_placement_with_its_subtree_and_ignores_the_root_transform() {
        let files = files();
        let path = write(
            &files.dir,
            "attachment.glb",
            &rigid_glb(
                r#"{"name":"Root","children":[1,4]},
                   {"name":"CFrontSight","children":[2],"translation":[0,0,-4]},
                   {"name":"Post","children":[3],"translation":[0,1,0]},
                   {"name":"Post:0","mesh":0,"translation":[1,0,0]},
                   {"name":"Body:0","mesh":0}"#,
            ),
        );
        let root_transform = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));
        let to_joint = Mat4::from_translation(Vec3::new(0.0, 0.0, -9.0));
        let moved = [NodePlacement {
            name: "CFrontSight",
            to_joint,
        }];

        let mesh = SkinnedMesh::load_rigid_attached(
            &path,
            &files.skeleton,
            HAND,
            root_transform,
            &[],
            &moved,
        )
        .unwrap();

        let at = |name: &str| positions(mesh.parts.iter().find(|part| part.node == name).unwrap());
        let post = Vec3::new(1.0, 1.0, -9.0);
        assert_eq!(at("Post:0"), [post, Vec3::X + post, Vec3::Y + post]);
        let body = Vec3::new(10.0, 0.0, 0.0);
        assert_eq!(at("Body:0"), [body, Vec3::X + body, Vec3::Y + body]);
    }

    #[test]
    fn the_root_transform_places_the_whole_model_in_the_joints_space() {
        let files = files();
        let path = write(
            &files.dir,
            "attachment.glb",
            &rigid_glb(
                r#"{"name":"Root","children":[1],"translation":[0,0,1]},
                   {"name":"Knob:0","mesh":0}"#,
            ),
        );
        let placement = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));

        let placed =
            SkinnedMesh::load_rigid_attached(&path, &files.skeleton, HAND, placement, &[], &[])
                .unwrap();
        let unplaced = SkinnedMesh::load_rigid_attached(
            &path,
            &files.skeleton,
            HAND,
            Mat4::IDENTITY,
            &[],
            &[],
        )
        .unwrap();

        let moved: Vec<Vec3> = positions(&unplaced.parts[0])
            .into_iter()
            .map(|at| at + Vec3::new(10.0, 0.0, 0.0))
            .collect();
        assert_eq!(positions(&placed.parts[0]), moved);
    }

    #[test]
    fn hidden_and_skipped_nodes_are_left_out_with_their_subtrees() {
        let files = files();
        let mesh = load(
            &files,
            r#"{"name":"Root","children":[1,2,4]},
               {"name":"Glow","mesh":0,"extras":{"hidden":true}},
               {"name":"Stealth","children":[3]},
               {"name":"Stealth:0","mesh":0},
               {"name":"Screen:0","mesh":0}"#,
            &["Stealth"],
        )
        .unwrap();

        let nodes: Vec<&str> = mesh.parts.iter().map(|part| part.node.as_str()).collect();
        assert_eq!(nodes, ["Screen:0"]);
    }

    #[test]
    fn a_model_whose_meshes_are_all_left_out_is_refused() {
        let files = files();
        let error = load(
            &files,
            r#"{"name":"Root","children":[1]},{"name":"Only","mesh":0}"#,
            &["Only"],
        )
        .err()
        .unwrap();

        assert!(
            matches!(error, SkinnedMeshError::NoRigidPrimitives),
            "{error}"
        );
    }

    #[test]
    fn a_skinned_mesh_node_is_refused_rather_than_placed_rigidly() {
        let files = files();
        let path = write(
            &files.dir,
            "skinned.glb",
            &skinned_glb(r#"{"name":"Root"}"#, &[0]),
        );

        let error = SkinnedMesh::load_rigid_attached(
            &path,
            &files.skeleton,
            HAND,
            Mat4::IDENTITY,
            &[],
            &[],
        )
        .err()
        .unwrap();

        assert!(
            matches!(&error, SkinnedMeshError::SkinnedNodeInRigidAttachment(node) if node == "BodyMesh"),
            "{error}"
        );
    }
}
