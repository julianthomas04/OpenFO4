//! A converted character asset folder: the converter's animation index, the clip packs it lists
//! and the skeleton it names.

use std::io::ErrorKind;
use std::path::Path;

use glam::Mat4;
use serde::Deserialize;
use thiserror::Error;

use super::gltf_import::{AnimationAsset, ImportError};
use super::pose::{PoseError, local_to_model};
use super::pose_ops::AdditiveMode;
use super::skeleton::{Skeleton, SkeletonError};
use crate::assets::layout::MESHES_DIR;

pub const ANIM_INDEX_FILE: &str = "skeleton.anims.json";
/// The first-person character folder below the asset root.
pub const FIRST_PERSON_ASSETS_DIR: &str = "meshes/Actors/Character/_1stPerson/CharacterAssets";

#[derive(Debug, Error)]
pub enum AnimIndexError {
    #[error("animation index '{path}' does not exist; run the installer's animation conversion")]
    Missing { path: String },
    #[error("animation index '{path}' cannot be read: {source}")]
    Unreadable {
        path: String,
        source: std::io::Error,
    },
    #[error("animation index '{path}' is malformed: {source}")]
    Malformed {
        path: String,
        source: serde_json::Error,
    },
    #[error("animation index '{path}': {source}")]
    BlendHints {
        path: String,
        source: BlendHintMismatch,
    },
}

#[derive(Debug, Error)]
pub enum SkeletonPathError {
    #[error("animation index '{path}' names skeleton '{name}', which is not a relative path")]
    NotRelative { path: String, name: String },
    #[error(
        "animation index '{path}' names skeleton '{name}', which leaves the '{MESHES_DIR}' folder"
    )]
    EscapesMeshes { path: String, name: String },
}

#[derive(Debug, Error)]
pub enum CharacterAssetsError {
    #[error(transparent)]
    Index(#[from] AnimIndexError),
    #[error(transparent)]
    SkeletonPath(#[from] SkeletonPathError),
}

/// A converted animation file (a skeleton or a clip pack) that could not be read.
#[derive(Debug, Error)]
pub enum AnimationFileError {
    #[error("'{path}' does not exist")]
    Missing { path: String },
    #[error("'{path}': {source}")]
    Import { path: String, source: ImportError },
}

#[derive(Debug, Error)]
pub enum SkeletonLoadError {
    #[error("skeleton {0}")]
    File(#[from] AnimationFileError),
    #[error("skeleton '{0}' has no joints")]
    Empty(String),
    #[error("rig of clip pack '{path}' does not fit the skeleton: {source}")]
    Rig { path: String, source: SkeletonError },
}

/// One clip pack as listed by the converter's index: the clip names are known
/// without opening the (possibly huge) pack file.
#[derive(Debug, Deserialize)]
pub struct ClipPackEntry {
    pub file: String,
    pub clips: Vec<String>,
    /// The clips of `clips` that store deltas to add onto another pose. An index written before
    /// the converter listed them has none.
    #[serde(default, rename = "additiveClips")]
    pub additive_clips: Vec<String>,
    /// The Havok blend hint of each clip of `clips`, in the same order. Older indexes have none.
    #[serde(default, rename = "clipBlendHints")]
    pub clip_blend_hints: Option<Vec<ClipBlendHint>>,
}

/// How a clip combines with the pose below it: the blend hint of its Havok animation binding.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClipBlendHint {
    Normal,
    /// `ADDITIVE`: deltas in the joint's own frame.
    Additive,
    /// `ADDITIVE_DEPRECATED`: deltas in the parent's frame.
    AdditiveDeprecated,
}

/// A pack whose blend hints do not pair up with its clips.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("pack '{pack}' has {hints} blend hints for {clips} clips")]
pub struct BlendHintMismatch {
    pub pack: String,
    pub hints: usize,
    pub clips: usize,
}

impl ClipPackEntry {
    /// Blend hints, when present, must name every clip.
    pub fn check_blend_hints(&self) -> Result<(), BlendHintMismatch> {
        match &self.clip_blend_hints {
            Some(hints) if hints.len() != self.clips.len() => Err(BlendHintMismatch {
                pack: self.file.clone(),
                hints: hints.len(),
                clips: self.clips.len(),
            }),
            _ => Ok(()),
        }
    }

    /// Each additive clip of the pack with the order its deltas apply in. Without blend hints the
    /// clips of `additiveClips` count as deprecated-style additive, the convention used so far.
    pub fn additive_modes(&self) -> Result<Vec<(&str, AdditiveMode)>, BlendHintMismatch> {
        self.check_blend_hints()?;
        Ok(match &self.clip_blend_hints {
            Some(hints) => self
                .clips
                .iter()
                .zip(hints)
                .filter_map(|(clip, hint)| match hint {
                    ClipBlendHint::Normal => None,
                    ClipBlendHint::Additive => Some((clip.as_str(), AdditiveMode::Local)),
                    ClipBlendHint::AdditiveDeprecated => {
                        Some((clip.as_str(), AdditiveMode::Parent))
                    }
                })
                .collect(),
            None => self
                .additive_clips
                .iter()
                .map(|clip| (clip.as_str(), AdditiveMode::Parent))
                .collect(),
        })
    }
}

#[derive(Debug, Deserialize)]
struct AnimIndex {
    /// The converted NIF skeleton: the full render hierarchy the bodies are
    /// skinned to. The clips (Havok, a subset of its bones) bind to it by name.
    skeleton: String,
    packs: Vec<ClipPackEntry>,
}

/// A character folder as its index describes it.
pub struct CharacterAssets {
    /// The folder holding the index and the packs.
    pub dir: String,
    /// Full path of the skeleton the index names.
    pub skeleton_path: String,
    pub packs: Vec<ClipPackEntry>,
}

impl CharacterAssets {
    /// Reads the index of `assets_dir` (relative to `asset_root`) and resolves its skeleton.
    pub fn open(asset_root: &str, assets_dir: &str) -> Result<Self, CharacterAssetsError> {
        let dir = format!("{asset_root}/{assets_dir}");
        let index_path = format!("{dir}/{ANIM_INDEX_FILE}");
        let index = read_index(&index_path)?;
        let skeleton = resolve_skeleton_path(&index_path, assets_dir, &index.skeleton)?;
        Ok(Self {
            dir,
            skeleton_path: format!("{asset_root}/{skeleton}"),
            packs: index.packs,
        })
    }

    pub fn load_skeleton(&self) -> Result<Skeleton, SkeletonLoadError> {
        load_skeleton(&self.skeleton_path)
    }

    /// The skeleton plus the bones of the rig the clips are authored on that it lacks, e.g. the
    /// weapon bones the converted render skeleton does not carry. The packs of a folder share
    /// one rig, so the first pack gives it.
    pub fn load_rig_skeleton(&self) -> Result<Skeleton, SkeletonLoadError> {
        let skeleton = self.load_skeleton()?;
        let Some(pack) = self.packs.first() else {
            return Ok(skeleton);
        };
        let path = format!("{}/{}", self.dir, pack.file);
        let rig = load_skeleton_only(&path)?;
        skeleton
            .extended_with(&rig)
            .map_err(|source| SkeletonLoadError::Rig { path, source })
    }
}

fn read_index(path: &str) -> Result<AnimIndex, AnimIndexError> {
    let text = std::fs::read_to_string(path).map_err(|source| match source.kind() {
        ErrorKind::NotFound => AnimIndexError::Missing {
            path: path.to_owned(),
        },
        _ => AnimIndexError::Unreadable {
            path: path.to_owned(),
            source,
        },
    })?;
    let index: AnimIndex =
        serde_json::from_str(&text).map_err(|source| AnimIndexError::Malformed {
            path: path.to_owned(),
            source,
        })?;
    for pack in &index.packs {
        pack.check_blend_hints()
            .map_err(|source| AnimIndexError::BlendHints {
                path: path.to_owned(),
                source,
            })?;
    }
    Ok(index)
}

/// Resolves the index's `skeleton` against the index folder (both relative to
/// the asset root) into a normalized asset-root-relative path, lexically: `..`
/// may climb out of the unit but never out of the meshes folder.
fn resolve_skeleton_path(
    index_path: &str,
    assets_dir: &str,
    skeleton: &str,
) -> Result<String, SkeletonPathError> {
    let not_relative = || SkeletonPathError::NotRelative {
        path: index_path.to_owned(),
        name: skeleton.to_owned(),
    };
    let escapes = || SkeletonPathError::EscapesMeshes {
        path: index_path.to_owned(),
        name: skeleton.to_owned(),
    };
    let name = skeleton.replace('\\', "/");
    if name.is_empty() || name.starts_with('/') || name.contains(':') {
        return Err(not_relative());
    }
    let mut resolved: Vec<&str> = assets_dir
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                resolved.pop().ok_or_else(escapes)?;
            }
            normal => resolved.push(normal),
        }
    }
    if resolved.len() < 2 || resolved[0] != MESHES_DIR {
        return Err(escapes());
    }
    Ok(resolved.join("/"))
}

/// Imports the converted animation file at `path`, telling a missing file from a broken one.
pub fn load_animation_file(path: &str) -> Result<AnimationAsset, AnimationFileError> {
    if !Path::new(path).is_file() {
        return Err(AnimationFileError::Missing {
            path: path.to_owned(),
        });
    }
    AnimationAsset::load(path).map_err(|source| AnimationFileError::Import {
        path: path.to_owned(),
        source,
    })
}

fn load_skeleton_only(path: &str) -> Result<Skeleton, AnimationFileError> {
    if !Path::new(path).is_file() {
        return Err(AnimationFileError::Missing {
            path: path.to_owned(),
        });
    }
    AnimationAsset::load_skeleton_only(path).map_err(|source| AnimationFileError::Import {
        path: path.to_owned(),
        source,
    })
}

pub fn load_skeleton(path: &str) -> Result<Skeleton, SkeletonLoadError> {
    let skeleton = load_animation_file(path)?.skeleton;
    if skeleton.is_empty() {
        return Err(SkeletonLoadError::Empty(path.to_owned()));
    }
    Ok(skeleton)
}

/// Model-space transform of every joint in the rest pose.
pub fn rest_model_pose(skeleton: &Skeleton) -> Result<Vec<Mat4>, PoseError> {
    let mut pose = vec![Mat4::IDENTITY; skeleton.len()];
    local_to_model(skeleton, skeleton.rest_pose(), &mut pose)?;
    Ok(pose)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::test_glb::glb_container;

    fn resolved(assets_dir: &str, skeleton: &str) -> Option<String> {
        resolve_skeleton_path("index", assets_dir, skeleton).ok()
    }

    #[test]
    fn a_skeleton_beside_the_index_resolves_below_the_meshes_folder() {
        assert_eq!(
            resolved("meshes/Actors/Dog/CharacterAssets", "skeleton.glb").as_deref(),
            Some("meshes/Actors/Dog/CharacterAssets/skeleton.glb")
        );
    }

    #[test]
    fn a_skeleton_may_climb_out_of_its_unit_but_not_out_of_the_meshes_folder() {
        assert_eq!(
            resolved(
                "meshes/Actors/Turret/CharacterAssets/Mounted",
                "..\\TurretMountedSkeleton.glb"
            )
            .as_deref(),
            Some("meshes/Actors/Turret/CharacterAssets/TurretMountedSkeleton.glb")
        );
        assert!(matches!(
            resolve_skeleton_path("index", "meshes/Actors/Dog", "../../../skeleton.glb"),
            Err(SkeletonPathError::EscapesMeshes { .. })
        ));
    }

    #[test]
    fn a_unit_outside_the_meshes_folder_of_the_layout_is_rejected() {
        assert!(resolved("textures/Actors/Dog", "skeleton.glb").is_none());
    }

    #[test]
    fn an_absolute_skeleton_path_is_not_relative() {
        assert!(matches!(
            resolve_skeleton_path("index", "meshes/Actors/Dog", "C:/skeleton.glb"),
            Err(SkeletonPathError::NotRelative { .. })
        ));
    }

    #[test]
    fn a_folder_without_an_index_is_reported() {
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            CharacterAssets::open(root.path().to_str().unwrap(), "meshes/Unit"),
            Err(CharacterAssetsError::Index(AnimIndexError::Missing { .. }))
        ));
    }

    #[test]
    fn an_index_that_cannot_be_read_is_reported() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("meshes/Unit").join(ANIM_INDEX_FILE)).unwrap();
        assert!(matches!(
            CharacterAssets::open(root.path().to_str().unwrap(), "meshes/Unit"),
            Err(CharacterAssetsError::Index(
                AnimIndexError::Unreadable { .. }
            ))
        ));
    }

    #[test]
    fn a_skeleton_without_joints_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("rig.glb");
        std::fs::write(
            &path,
            glb_container(
                r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[]}],"nodes":[]}"#,
                &[],
            ),
        )
        .unwrap();
        assert!(matches!(
            load_skeleton(path.to_str().unwrap()),
            Err(SkeletonLoadError::Empty(_))
        ));
    }

    fn open_index(text: &str) -> Result<CharacterAssets, CharacterAssetsError> {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("meshes/Unit");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(ANIM_INDEX_FILE), text).unwrap();
        CharacterAssets::open(root.path().to_str().unwrap(), "meshes/Unit")
    }

    #[test]
    fn blend_hints_are_read_per_clip() {
        let assets = open_index(
            r#"{"skeleton":"rig.glb","packs":[{"file":"P.glb","clips":["A","B"],
                "clipBlendHints":["normal","additive"]}]}"#,
        )
        .unwrap();
        assert_eq!(
            assets.packs[0].clip_blend_hints,
            Some(vec![ClipBlendHint::Normal, ClipBlendHint::Additive])
        );
        assert_eq!(
            assets.packs[0].additive_modes(),
            Ok(vec![("B", AdditiveMode::Local)])
        );
    }

    #[test]
    fn an_index_without_blend_hints_still_loads() {
        let assets =
            open_index(r#"{"skeleton":"rig.glb","packs":[{"file":"P.glb","clips":["A"]}]}"#)
                .unwrap();
        assert_eq!(assets.packs[0].clip_blend_hints, None);
    }

    #[test]
    fn blend_hints_that_do_not_match_the_clips_are_a_load_error() {
        let result = open_index(
            r#"{"skeleton":"rig.glb","packs":[{"file":"P.glb","clips":["A","B"],
                "clipBlendHints":["normal"]}]}"#,
        );
        assert!(matches!(
            result,
            Err(CharacterAssetsError::Index(AnimIndexError::BlendHints {
                source: BlendHintMismatch {
                    hints: 1,
                    clips: 2,
                    ..
                },
                ..
            }))
        ));
    }

    #[test]
    fn a_malformed_index_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("meshes/Unit");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(ANIM_INDEX_FILE), r#"{"packs":[]}"#).unwrap();
        assert!(matches!(
            CharacterAssets::open(root.path().to_str().unwrap(), "meshes/Unit"),
            Err(CharacterAssetsError::Index(
                AnimIndexError::Malformed { .. }
            ))
        ));
    }

    #[test]
    fn the_skeleton_named_by_the_index_resolves_against_the_asset_root() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("meshes/Unit");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(ANIM_INDEX_FILE),
            r#"{"skeleton":"rig.glb","packs":[]}"#,
        )
        .unwrap();
        let root = root.path().to_str().unwrap();
        let assets = CharacterAssets::open(root, "meshes/Unit").unwrap();
        assert_eq!(assets.skeleton_path, format!("{root}/meshes/Unit/rig.glb"));
        assert!(matches!(
            assets.load_skeleton(),
            Err(SkeletonLoadError::File(AnimationFileError::Missing { .. }))
        ));
    }

    /// A character folder with a skeleton of `skeleton_nodes` and, when `rig_nodes` is given, one
    /// clip pack whose rig is `rig_nodes` (glTF node lists as JSON).
    fn rig_folder(
        skeleton_nodes: &str,
        rig_nodes: Option<&str>,
    ) -> (tempfile::TempDir, CharacterAssets) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("meshes/Unit");
        std::fs::create_dir_all(&dir).unwrap();
        let glb = |nodes: &str| {
            glb_container(
                &format!(
                    r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{nodes}]}}"#
                ),
                &[],
            )
        };
        std::fs::write(dir.join("rig.glb"), glb(skeleton_nodes)).unwrap();
        let packs = match rig_nodes {
            Some(nodes) => {
                std::fs::write(dir.join("Pack.glb"), glb(nodes)).unwrap();
                r#"[{"file":"Pack.glb","clips":[]}]"#
            }
            None => "[]",
        };
        std::fs::write(
            dir.join(ANIM_INDEX_FILE),
            format!(r#"{{"skeleton":"rig.glb","packs":{packs}}}"#),
        )
        .unwrap();
        let assets = CharacterAssets::open(root.path().to_str().unwrap(), "meshes/Unit").unwrap();
        (root, assets)
    }

    const BODY_NODES: &str = r#"{"name":"Root","children":[1]},{"name":"Hand"}"#;

    #[test]
    fn the_rig_skeleton_adds_the_bones_of_the_first_packs_rig_below_their_parents() {
        let (_root, assets) = rig_folder(
            BODY_NODES,
            Some(
                r#"{"name":"Root","children":[1]},{"name":"Hand","children":[2]},{"name":"WEAPON"}"#,
            ),
        );
        let skeleton = assets.load_rig_skeleton().unwrap();
        assert_eq!(skeleton.len(), 3);
        assert_eq!(skeleton.index_of("Hand"), Some(1), "existing indices stay");
        assert_eq!(skeleton.index_of("WEAPON"), Some(2));
        assert_eq!(skeleton.parents()[2], Some(1));
    }

    #[test]
    fn without_clip_packs_the_rig_skeleton_is_the_skeleton() {
        let (_root, assets) = rig_folder(BODY_NODES, None);
        let skeleton = assets.load_rig_skeleton().unwrap();
        assert_eq!(skeleton.len(), assets.load_skeleton().unwrap().len());
        assert_eq!(skeleton.index_of("WEAPON"), None);
    }

    #[test]
    fn a_rig_bone_whose_parent_is_unknown_is_reported_with_the_pack() {
        let (_root, assets) = rig_folder(
            BODY_NODES,
            Some(r#"{"name":"Elsewhere","children":[1]},{"name":"WEAPON"}"#),
        );
        let Err(SkeletonLoadError::Rig { path, source }) = assets.load_rig_skeleton() else {
            panic!("the rig does not fit the skeleton");
        };
        assert!(path.ends_with("Pack.glb"), "{path}");
        assert!(matches!(source, SkeletonError::UnplacedBone { name } if name == "Elsewhere"));
    }

    #[test]
    fn a_missing_first_pack_file_is_reported() {
        let (root, assets) = rig_folder(BODY_NODES, Some(BODY_NODES));
        std::fs::remove_file(root.path().join("meshes/Unit/Pack.glb")).unwrap();
        assert!(matches!(
            assets.load_rig_skeleton(),
            Err(SkeletonLoadError::File(AnimationFileError::Missing { .. }))
        ));
    }
}
