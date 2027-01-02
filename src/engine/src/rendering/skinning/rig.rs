use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use glam::{Mat4, Vec3};

use super::gpu_mesh::GpuSkinnedMesh;
use super::materials::{CharacterGpuContext, MaterialOverride, NodeMaterial, PartPolicy};
use super::skin_joints::{JointMergeError, merge_missing_skin_joints};
use crate::anim::character_assets::{
    AnimationFileError, CharacterAssets, CharacterAssetsError, ClipPackEntry, SkeletonLoadError,
    load_animation_file, load_skeleton, rest_model_pose,
};
use crate::anim::{Clip, JointIndex, PoseError, Skeleton};
use crate::assets::types::skinned_mesh::{NodePlacement, SkinnedMesh, SkinnedMeshError};
use crate::rendering::frustum::Aabb;

pub const CHARACTER_ASSETS_DIR: &str = "CharacterAssets";
/// Slack around the animated joints for what the offset bound does not cover (engine units).
const BOUNDS_PAD: f32 = 1.0;

/// Asset paths of one creature. `assets_dir` is the folder holding the unit's
/// animation index, relative to the asset root; bodies are file names inside it.
pub struct CreatureDef {
    pub name: String,
    pub assets_dir: String,
    pub bodies: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum CreatureLoadError {
    #[error(transparent)]
    Assets(#[from] CharacterAssetsError),
    #[error(transparent)]
    Skeleton(#[from] SkeletonLoadError),
    #[error(transparent)]
    RestPose(#[from] PoseError),
    #[error(transparent)]
    JointMerge(#[from] JointMergeError),
    #[error("creature has no body meshes")]
    NoBodies,
    #[error("the carrier skeleton has no '{joint}' joint to attach '{path}' to")]
    NoAttachmentJoint { path: String, joint: String },
    #[error("body '{path}' does not exist")]
    BodyMissing { path: String },
    #[error("body '{path}': {source}")]
    Body {
        path: String,
        source: SkinnedMeshError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum PackLoadError {
    #[error("clip pack index {index} is out of range, the creature has {count} packs")]
    UnknownPack { index: usize, count: usize },
    #[error("clip pack {0}")]
    File(#[from] AnimationFileError),
}

/// The clips of one pack file, as imported.
pub struct LoadedPack {
    clips: Vec<Clip>,
    by_name: HashMap<String, usize>,
}

impl LoadedPack {
    fn new(clips: Vec<Clip>) -> Self {
        let by_name = clips
            .iter()
            .enumerate()
            .map(|(index, clip)| (clip.name().to_owned(), index))
            .collect();
        Self { clips, by_name }
    }

    pub fn clip_named(&self, name: &str) -> Option<&Clip> {
        self.by_name.get(name).map(|&index| &self.clips[index])
    }
}

/// A rigid model and the carrier joint it rides, e.g. the Pip-Boy on `PipboyBone` or a weapon on
/// `WEAPON`.
#[derive(Clone, Copy, Debug)]
pub struct RigidAttachmentDef<'a> {
    /// Full file path of the model.
    pub path: &'a str,
    /// The carrier's joint the model's root rides on.
    pub joint: &'a str,
    /// Where the model's root sits in that joint's space; identity for a model made for the joint.
    pub root_transform: Mat4,
    /// Nodes left out with their subtrees, besides those the converter hides.
    pub skipped_nodes: &'a [&'a str],
    /// Nodes that sit elsewhere than their file keeps them, with their subtrees.
    pub moved_nodes: &'a [NodePlacement<'a>],
    /// Mesh nodes that draw with a material made elsewhere instead of their own.
    pub node_materials: &'a [NodeMaterial<'a>],
}

/// A rigid attachment's model as read from disk and the carrier joint it rides: pure CPU data,
/// e.g. for reading the geometry of one of its nodes before the upload.
pub struct ParsedAttachment {
    pub joint: JointIndex,
    pub mesh: SkinnedMesh,
}

/// Everything shared by all instances of one creature. Clip packs load on first use.
pub struct CreatureRig {
    pub name: String,
    pub skeleton: Skeleton,
    pub meshes: Vec<GpuSkinnedMesh>,
    rest_model_pose: Vec<Mat4>,
    pose_pad: f32,
    /// Per skeleton joint, the largest distance to a vertex it influences, over all bodies.
    joint_reach: Vec<f32>,
    pack_dir: String,
    packs: Vec<ClipPackEntry>,
    loaded_packs: Mutex<HashMap<usize, Arc<LoadedPack>>>,
    /// `[mesh][skin]` -> ordinal of that skin's palette slice within an instance.
    skin_slots: Vec<Vec<usize>>,
    skin_slot_count: usize,
}

impl CreatureRig {
    pub fn skinned_attachment(
        carrier: &CreatureRig,
        path: &str,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        let body = read_skinned_attachment(path, &carrier.skeleton)?;
        let mesh =
            GpuSkinnedMesh::upload(&body, PartPolicy::Attachment(&[]), gpu).map_err(|source| {
                CreatureLoadError::Body {
                    path: path.to_owned(),
                    source,
                }
            })?;
        Ok(Self::assemble(
            path.to_owned(),
            carrier.skeleton.clone(),
            carrier.rest_model_pose.clone(),
            vec![mesh],
            String::new(),
            Vec::new(),
        ))
    }

    pub fn load(
        def: &CreatureDef,
        asset_root: &str,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        let assets = CharacterAssets::open(asset_root, &def.assets_dir)?;
        let skeleton = assets.load_skeleton()?;

        let rest_model_pose = rest_model_pose(&skeleton)?;
        let body_paths: Vec<String> = def
            .bodies
            .iter()
            .map(|body| format!("{}/{body}", assets.dir))
            .collect();
        require_bodies(&body_paths)?;
        let bodies = parse_bodies(&body_paths, &skeleton)?;
        let meshes = upload_bodies(&bodies, gpu)?;
        Ok(Self::assemble(
            def.name.clone(),
            skeleton,
            rest_model_pose,
            meshes,
            assets.dir,
            assets.packs,
        ))
    }

    /// A rig of `skeleton` wearing meshes from anywhere, e.g. the
    /// first-person skeleton with bodies of another folder. Paths are full file paths. Skin joints
    /// of the bodies that the skeleton lacks are merged into it (see `merge_missing_skin_joints`),
    /// so the rig's pose has one matrix per merged joint. Helper joints that hang below no bone in
    /// a body are placed by the skeleton at `reference_skeleton_path`. It has no clip packs.
    pub fn from_paths(
        name: &str,
        skeleton: &Skeleton,
        reference_skeleton_path: &str,
        body_paths: &[impl AsRef<str>],
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        let assets = RigAssets::parse(skeleton, reference_skeleton_path, body_paths)?;
        let meshes = upload_bodies(&assets.bodies, gpu)?;
        Ok(Self::assemble(
            name.to_owned(),
            assets.skeleton,
            assets.rest_model_pose,
            meshes,
            String::new(),
            Vec::new(),
        ))
    }

    /// Reads the model of `def` for a joint of the `carrier` skeleton (see
    /// `SkinnedMesh::load_rigid_attached`).
    pub fn parse_rigid_attachment(
        carrier: &Skeleton,
        def: &RigidAttachmentDef<'_>,
    ) -> Result<ParsedAttachment, CreatureLoadError> {
        require_body_file(def.path)?;
        let joint =
            carrier
                .index_of(def.joint)
                .ok_or_else(|| CreatureLoadError::NoAttachmentJoint {
                    path: def.path.to_owned(),
                    joint: def.joint.to_owned(),
                })?;
        let body_error = |source| CreatureLoadError::Body {
            path: def.path.to_owned(),
            source,
        };
        let mesh = SkinnedMesh::load_rigid_attached(
            def.path,
            carrier,
            joint,
            def.root_transform,
            def.skipped_nodes,
            def.moved_nodes,
        )
        .map_err(body_error)?;
        Ok(ParsedAttachment { joint, mesh })
    }

    /// A rigid model riding a joint of `carrier`, as a rig of the carrier's skeleton: an instance
    /// posed with the carrier's model pose and placed with its transform draws the model on the
    /// joint. It has no clip packs; its name is the model path.
    pub fn rigid_attachment(
        carrier: &CreatureRig,
        def: &RigidAttachmentDef<'_>,
        parsed: &ParsedAttachment,
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        let mesh = GpuSkinnedMesh::upload(
            &parsed.mesh,
            PartPolicy::Attachment(def.node_materials),
            gpu,
        )
        .map_err(|source| CreatureLoadError::Body {
            path: def.path.to_owned(),
            source,
        })?;
        Ok(Self::assemble(
            def.path.to_owned(),
            carrier.skeleton.clone(),
            carrier.rest_model_pose.clone(),
            vec![mesh],
            String::new(),
            Vec::new(),
        ))
    }

    /// A placed prop's own skinned model as a rig, with the placement's
    /// material swaps applied. It has no clip packs; `name` is the model path.
    pub fn from_prop_model(
        name: &str,
        model: &PropModel,
        overrides: &[MaterialOverride],
        gpu: &mut CharacterGpuContext,
    ) -> Result<Self, CreatureLoadError> {
        let mesh = GpuSkinnedMesh::upload(&model.mesh, PartPolicy::Prop(overrides), gpu).map_err(
            |source| CreatureLoadError::Body {
                path: name.to_owned(),
                source,
            },
        )?;
        Ok(Self::assemble(
            name.to_owned(),
            model.skeleton.clone(),
            model.rest_model_pose.clone(),
            vec![mesh],
            String::new(),
            Vec::new(),
        ))
    }

    fn assemble(
        name: String,
        skeleton: Skeleton,
        rest_model_pose: Vec<Mat4>,
        meshes: Vec<GpuSkinnedMesh>,
        pack_dir: String,
        packs: Vec<ClipPackEntry>,
    ) -> Self {
        let mut joint_reach = vec![0.0_f32; skeleton.len()];
        for mesh in &meshes {
            for (total, &reach) in joint_reach.iter_mut().zip(&mesh.joint_reaches) {
                *total = total.max(reach);
            }
        }
        let pose_pad = joint_reach.iter().copied().fold(0.0, f32::max) + BOUNDS_PAD;

        let mut skin_slot_count = 0;
        let skin_slots = meshes
            .iter()
            .map(|mesh| {
                mesh.inverse_binds
                    .iter()
                    .map(|_| {
                        skin_slot_count += 1;
                        skin_slot_count - 1
                    })
                    .collect()
            })
            .collect();

        Self {
            name,
            skeleton,
            meshes,
            rest_model_pose,
            pose_pad,
            joint_reach,
            pack_dir,
            packs,
            loaded_packs: Mutex::new(HashMap::new()),
            skin_slots,
            skin_slot_count,
        }
    }

    pub fn packs(&self) -> &[ClipPackEntry] {
        &self.packs
    }

    pub fn rest_model_pose(&self) -> &[Mat4] {
        &self.rest_model_pose
    }

    /// Loads the pack on first request and shares it afterwards.
    pub fn load_pack(&self, pack: usize) -> Result<Arc<LoadedPack>, PackLoadError> {
        let entry = self.packs.get(pack).ok_or(PackLoadError::UnknownPack {
            index: pack,
            count: self.packs.len(),
        })?;
        let mut loaded = self
            .loaded_packs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = loaded.get(&pack) {
            return Ok(Arc::clone(existing));
        }
        let clips = load_animation_file(&format!("{}/{}", self.pack_dir, entry.file))?.clips;
        let pack_clips = Arc::new(LoadedPack::new(clips));
        loaded.insert(pack, Arc::clone(&pack_clips));
        Ok(pack_clips)
    }

    /// Model-space bounds of a pose: the joint positions padded by the largest
    /// distance any vertex keeps from its joints.
    pub fn pose_bounds(&self, model_pose: &[Mat4]) -> Aabb {
        let mut bounds = Aabb {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        };
        for joint in model_pose {
            let position = joint.w_axis.truncate();
            bounds.min = bounds.min.min(position);
            bounds.max = bounds.max.max(position);
        }
        Aabb {
            min: bounds.min - Vec3::splat(self.pose_pad),
            max: bounds.max + Vec3::splat(self.pose_pad),
        }
    }

    /// Per joint, the largest distance to a vertex it influences; 0 when it influences none.
    pub fn joint_reach(&self) -> &[f32] {
        &self.joint_reach
    }

    /// Largest distance any vertex keeps from its joints, plus a safety margin.
    pub fn pose_pad(&self) -> f32 {
        self.pose_pad
    }

    pub fn palette_len(&self) -> usize {
        self.skin_slot_count * self.skeleton.len()
    }

    /// Palette index, relative to an instance's offset, of the matrices a part's skin uses.
    pub fn palette_start(&self, mesh: usize, skin: usize) -> usize {
        self.skin_slots[mesh][skin] * self.skeleton.len()
    }

    /// Appends `model[joint] * inverse_bind[joint]` for every skin, in `palette_start` order.
    pub fn write_palette(&self, model_pose: &[Mat4], out: &mut Vec<Mat4>) {
        for mesh in &self.meshes {
            for inverse_bind in &mesh.inverse_binds {
                out.extend(
                    model_pose
                        .iter()
                        .zip(inverse_bind)
                        .map(|(model, inverse)| *model * *inverse),
                );
            }
        }
    }

    pub fn release_textures(&self, gpu: &mut CharacterGpuContext) {
        release_mesh_textures(&self.meshes, gpu);
    }
}

pub(crate) fn read_skinned_attachment(
    path: &str,
    skeleton: &Skeleton,
) -> Result<SkinnedMesh, CreatureLoadError> {
    SkinnedMesh::load(path, skeleton).map_err(|source| CreatureLoadError::Body {
        path: path.to_owned(),
        source,
    })
}

fn release_mesh_textures(meshes: &[GpuSkinnedMesh], gpu: &mut CharacterGpuContext) {
    let references: Vec<_> = meshes
        .iter()
        .flat_map(GpuSkinnedMesh::texture_refs)
        .collect();
    gpu.release_textures(&references);
}

/// A body mesh read from disk, skinned to the skeleton it will be drawn with.
pub(crate) struct ParsedBody {
    path: String,
    mesh: SkinnedMesh,
}

/// The CPU side of a rig built by `CreatureRig::from_paths`.
pub(crate) struct RigAssets {
    pub(crate) skeleton: Skeleton,
    rest_model_pose: Vec<Mat4>,
    bodies: Vec<ParsedBody>,
}

impl RigAssets {
    pub(crate) fn parse(
        skeleton: &Skeleton,
        reference_skeleton_path: &str,
        body_paths: &[impl AsRef<str>],
    ) -> Result<Self, CreatureLoadError> {
        require_bodies(body_paths)?;
        let reference = load_skeleton(reference_skeleton_path)?;
        let skeleton = merge_missing_skin_joints(skeleton, &reference, body_paths)?;
        let bodies = parse_bodies(body_paths, &skeleton)?;
        Ok(Self {
            rest_model_pose: rest_model_pose(&skeleton)?,
            skeleton,
            bodies,
        })
    }
}

fn require_bodies(paths: &[impl AsRef<str>]) -> Result<(), CreatureLoadError> {
    if paths.is_empty() {
        return Err(CreatureLoadError::NoBodies);
    }
    paths
        .iter()
        .try_for_each(|path| require_body_file(path.as_ref()))
}

fn parse_bodies(
    paths: &[impl AsRef<str>],
    skeleton: &Skeleton,
) -> Result<Vec<ParsedBody>, CreatureLoadError> {
    paths
        .iter()
        .map(|path| {
            let path = path.as_ref();
            let mesh =
                SkinnedMesh::load(path, skeleton).map_err(|source| CreatureLoadError::Body {
                    path: path.to_owned(),
                    source,
                })?;
            Ok(ParsedBody {
                path: path.to_owned(),
                mesh,
            })
        })
        .collect()
}

/// A failing body releases the textures of the bodies uploaded before it.
fn upload_bodies(
    bodies: &[ParsedBody],
    gpu: &mut CharacterGpuContext,
) -> Result<Vec<GpuSkinnedMesh>, CreatureLoadError> {
    let mut meshes = Vec::with_capacity(bodies.len());
    for body in bodies {
        match GpuSkinnedMesh::upload(&body.mesh, PartPolicy::Creature, gpu) {
            Ok(mesh) => meshes.push(mesh),
            Err(source) => {
                release_mesh_textures(&meshes, gpu);
                return Err(CreatureLoadError::Body {
                    path: body.path.clone(),
                    source,
                });
            }
        }
    }
    Ok(meshes)
}

fn require_body_file(path: &str) -> Result<(), CreatureLoadError> {
    if Path::new(path).is_file() {
        Ok(())
    } else {
        Err(CreatureLoadError::BodyMissing {
            path: path.to_owned(),
        })
    }
}

/// A placed prop's model as read from disk: pure CPU data, so it can be parsed
/// off the render thread and uploaded later by `CreatureRig::from_prop_model`.
/// Its skeleton is the model's own node hierarchy.
pub struct PropModel {
    skeleton: Skeleton,
    mesh: SkinnedMesh,
    rest_model_pose: Vec<Mat4>,
}

impl PropModel {
    /// `path` is the full file path.
    pub fn parse(path: &str) -> Result<Self, CreatureLoadError> {
        require_body_file(path)?;
        let (skeleton, mesh) =
            SkinnedMesh::load_with_skeleton(path).map_err(|source| CreatureLoadError::Body {
                path: path.to_owned(),
                source,
            })?;
        if skeleton.is_empty() {
            return Err(SkeletonLoadError::Empty(path.to_owned()).into());
        }
        let rest_model_pose = rest_model_pose(&skeleton)?;
        Ok(Self {
            skeleton,
            mesh,
            rest_model_pose,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::skinning::test_fixtures::{
        skeleton_glb, skinned_glb, skinned_glb_with_binds, write,
    };

    #[test]
    fn loaded_attachment_palette_tracks_live_pose() {
        let dir = tempfile::tempdir().unwrap();
        let nodes = r#"{"name":"Root","children":[1]},{"name":"JointB"}"#;
        let skeleton_path = write(&dir, "skeleton.glb", &skeleton_glb(nodes));
        let skeleton = load_skeleton(&skeleton_path).unwrap();
        let binds = [
            Mat4::from_translation(Vec3::X),
            Mat4::from_translation(Vec3::Y * 2.0),
        ];
        let path = write(
            &dir,
            "attachment.glb",
            &skinned_glb_with_binds(nodes, &[0, 1], &binds),
        );
        let mesh = read_skinned_attachment(&path, &skeleton).unwrap();
        let gpu_mesh = GpuSkinnedMesh {
            parts: Vec::new(),
            inverse_binds: mesh.inverse_binds.clone(),
            joint_reaches: vec![0.0; 2],
        };
        let rig = CreatureRig::assemble(
            path,
            skeleton,
            vec![Mat4::IDENTITY; 2],
            vec![gpu_mesh],
            String::new(),
            Vec::new(),
        );
        let poses = [
            [
                Mat4::from_translation(Vec3::Z),
                Mat4::from_translation(Vec3::X * 3.0),
            ],
            [
                Mat4::from_translation(Vec3::Y * 4.0),
                Mat4::from_translation(Vec3::Z * 5.0),
            ],
        ];
        for pose in poses {
            let mut palette = Vec::new();
            rig.write_palette(&pose, &mut palette);
            for joint in 0..2 {
                assert!(palette[joint].abs_diff_eq(pose[joint] * binds[joint], 1e-6));
                let vertex = &mesh.parts[0].vertices[joint];
                let skin = &mesh.parts[0].skin_vertices[joint];
                let actual = palette[skin.joints[0] as usize]
                    .transform_point3(Vec3::from_array(vertex.position));
                let expected = (pose[joint] * binds[joint])
                    .transform_point3(Vec3::from_array(vertex.position));
                assert!(actual.abs_diff_eq(expected, 1e-6));
                assert!((skin.weights[0] - 1.0).abs() < 1e-6);
            }
        }
    }

    const PLAYER_NODES: &str =
        r#"{"name":"Root","children":[1]},{"name":"LArm_Hand","translation":[1,0,0]}"#;
    const HANDS_NODES: &str = r#"{"name":"Root","children":[1]},
        {"name":"LArm_Hand","children":[2]},
        {"name":"LArm_Finger11","translation":[0,0.5,0]}"#;

    /// Skeleton and bodies in separate folders, as the first-person assets are.
    struct Folders {
        _root: tempfile::TempDir,
        skeleton: String,
        body: String,
        hands: String,
    }

    impl Folders {
        fn bare(&self) -> Skeleton {
            crate::anim::character_assets::load_skeleton(&self.skeleton).unwrap()
        }
    }

    fn folders() -> Folders {
        let root = tempfile::tempdir().unwrap();
        for dir in ["player", "bodies"] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        let path = |name: &str| root.path().join(name).to_string_lossy().into_owned();
        let write_file = |name: &str, bytes: Vec<u8>| {
            std::fs::write(root.path().join(name), bytes).unwrap();
            path(name)
        };
        Folders {
            skeleton: write_file("player/skeleton.glb", skeleton_glb(PLAYER_NODES)),
            body: write_file(
                "bodies/body.glb",
                skinned_glb(
                    r#"{"name":"Root","children":[1]},{"name":"LArm_Hand"}"#,
                    &[0, 1],
                ),
            ),
            hands: write_file("bodies/hands.glb", skinned_glb(HANDS_NODES, &[1, 2])),
            _root: root,
        }
    }

    #[test]
    fn bodies_of_another_folder_are_skinned_to_the_skeleton_with_the_missing_joints_merged() {
        let folders = folders();

        let assets = RigAssets::parse(
            &folders.bare(),
            &folders.skeleton,
            &[&folders.body, &folders.hands],
        )
        .unwrap();

        assert_eq!(
            assets.skeleton.names(),
            ["Root", "LArm_Hand", "LArm_Finger11"]
        );
        assert_eq!(assets.rest_model_pose.len(), assets.skeleton.len());
        assert_eq!(assets.bodies.len(), 2);
        assert_eq!(assets.bodies[1].path, folders.hands);
        let hands = &assets.bodies[1].mesh;
        assert_eq!(hands.inverse_binds[0].len(), assets.skeleton.len());
        let finger = assets.skeleton.index_of("LArm_Finger11").unwrap();
        assert!(
            hands
                .parts
                .iter()
                .flat_map(|part| &part.skin_vertices)
                .any(|vertex| vertex.joints[0] == finger && vertex.weights[0] > 0.0),
            "a hands vertex is skinned to the merged finger joint"
        );
    }

    #[test]
    fn hands_skinning_a_joint_the_skeleton_lacks_do_not_load_against_the_bare_skeleton() {
        let folders = folders();
        let bare = crate::anim::character_assets::load_skeleton(&folders.skeleton).unwrap();

        let error = SkinnedMesh::load(&folders.hands, &bare).err().unwrap();

        assert!(matches!(error, SkinnedMeshError::UnknownJoint { .. }));
    }

    #[test]
    fn a_missing_body_file_is_reported_with_its_path() {
        let folders = folders();
        let missing = format!("{}.missing", folders.body);

        let error = RigAssets::parse(
            &folders.bare(),
            &folders.skeleton,
            &[&folders.body, &missing],
        )
        .err()
        .unwrap();

        assert!(
            matches!(&error, CreatureLoadError::BodyMissing { path } if *path == missing),
            "{error}"
        );
    }

    #[test]
    fn a_rig_without_bodies_is_rejected() {
        let folders = folders();

        let error = RigAssets::parse(&folders.bare(), &folders.skeleton, &[] as &[&str])
            .err()
            .unwrap();

        assert!(matches!(error, CreatureLoadError::NoBodies));
    }

    #[test]
    fn an_unresolvable_finger_parent_fails_the_rig() {
        let folders = folders();
        let dir = tempfile::tempdir().unwrap();
        let broken = write(
            &dir,
            "hands.glb",
            &skinned_glb(
                r#"{"name":"Root","children":[1]},{"name":"Knuckle","children":[2]},{"name":"Finger"}"#,
                &[0, 2],
            ),
        );

        let error = RigAssets::parse(&folders.bare(), &folders.skeleton, &[&broken])
            .err()
            .unwrap();

        assert!(matches!(error, CreatureLoadError::JointMerge(_)), "{error}");
    }
}
