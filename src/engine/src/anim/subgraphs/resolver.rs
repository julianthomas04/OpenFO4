use super::clip_catalog::ClipCatalog;
use crate::anim::behavior::{BoundClip, ClipSource};

/// The clips of one selected subgraph: resolves the animation names its behavior graph
/// authored through the subgraph's animation paths (see [`super::ClipNames`]).
pub struct AnimPathResolver<'a> {
    catalog: &'a mut ClipCatalog,
    anim_paths: &'a [String],
}

impl<'a> AnimPathResolver<'a> {
    pub fn new(catalog: &'a mut ClipCatalog, anim_paths: &'a [String]) -> Self {
        Self {
            catalog,
            anim_paths,
        }
    }
}

impl ClipSource for AnimPathResolver<'_> {
    fn clip(&mut self, raw_animation_name: &str) -> Option<BoundClip> {
        let name = self
            .catalog
            .names()
            .resolve(raw_animation_name, self.anim_paths)?
            .to_owned();
        self.catalog.bound(&name)
    }
}

/// Clips for any subgraph, looked up through the subgraph's animation paths: what an actor that
/// swaps subgraphs keeps, so each swap can bind the new graph's clips.
pub trait PathClipSource {
    fn clip(&mut self, raw_animation_name: &str, anim_paths: &[String]) -> Option<BoundClip>;
}

impl PathClipSource for ClipCatalog {
    fn clip(&mut self, raw_animation_name: &str, anim_paths: &[String]) -> Option<BoundClip> {
        AnimPathResolver::new(self, anim_paths).clip(raw_animation_name)
    }
}

/// A [`PathClipSource`] narrowed to one subgraph's animation paths.
pub struct SubgraphClips<'a> {
    source: &'a mut dyn PathClipSource,
    anim_paths: &'a [String],
}

impl<'a> SubgraphClips<'a> {
    pub fn new(source: &'a mut dyn PathClipSource, anim_paths: &'a [String]) -> Self {
        Self { source, anim_paths }
    }
}

impl ClipSource for SubgraphClips<'_> {
    fn clip(&mut self, raw_animation_name: &str) -> Option<BoundClip> {
        self.source.clip(raw_animation_name, self.anim_paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::character_assets::ANIM_INDEX_FILE;
    use crate::anim::clip_library::ClipLibrary;
    use crate::anim::pose_ops::AdditiveMode;
    use crate::anim::skeleton::{Skeleton, Trs};
    use crate::anim::test_glb::{TranslationClip, translation_pack_glb};
    use std::sync::Arc;

    const UNIT_DIR: &str = "meshes/Unit";
    const ROOT: &str = r"Unit\Animations";
    const GENERIC: &str = "Generic/Fire";
    const SPECIAL: &str = "Special/Fire";
    const ADDITIVE: &str = "Common/Aim";
    const UNBINDABLE: &str = "Common/Tail";

    fn clip(name: &str, node: usize) -> TranslationClip<'_> {
        TranslationClip {
            name,
            extras: r#"{"cycle":"loop"}"#,
            node,
            times: [0.0, 0.5],
            keys: [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        }
    }

    /// Four clips in one pack, the last one animating a node the skeleton lacks, and a fifth
    /// the index lists but the pack does not hold.
    fn catalog(root: &tempfile::TempDir) -> ClipCatalog {
        let dir = root.path().join(UNIT_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let pack = translation_pack_glb(
            r#"{"name":"Root"},{"name":"Tail"}"#,
            &[
                clip(GENERIC, 0),
                clip(SPECIAL, 0),
                clip(ADDITIVE, 0),
                clip(UNBINDABLE, 1),
            ],
        );
        std::fs::write(dir.join("Pack.anims.glb"), pack).unwrap();
        std::fs::write(
            dir.join(ANIM_INDEX_FILE),
            format!(
                r#"{{"skeleton":"rig.glb","packs":[{{"file":"Pack.anims.glb",
                    "clips":["{GENERIC}","{SPECIAL}","{ADDITIVE}","{UNBINDABLE}","Common/Gone"],
                    "additiveClips":["{ADDITIVE}"]}}]}}"#
            ),
        )
        .unwrap();
        let library = ClipLibrary::open(root.path().to_str().unwrap(), UNIT_DIR).unwrap();
        let skeleton = Skeleton::new(vec!["Root".into()], vec![None], vec![Trs::IDENTITY]).unwrap();
        ClipCatalog::new(library, Arc::new(skeleton), ROOT)
    }

    fn paths(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn a_generic_name_resolves_to_the_clip_of_the_subgraphs_folder() {
        let root = tempfile::tempdir().unwrap();
        let mut catalog = catalog(&root);
        let anim_paths = paths(&[r"Unit\Animations\Special"]);
        let found = AnimPathResolver::new(&mut catalog, &anim_paths)
            .clip(r"Animations\Generic\Fire.hkt")
            .unwrap();
        assert_eq!(found.clip.name(), SPECIAL);
        assert_eq!(found.additive, None);
    }

    #[test]
    fn without_a_matching_path_the_authored_folder_is_used() {
        let root = tempfile::tempdir().unwrap();
        let mut catalog = catalog(&root);
        let found = AnimPathResolver::new(&mut catalog, &[]).clip(r"Animations\Generic\Fire.hkx");
        assert_eq!(found.unwrap().clip.name(), GENERIC);
    }

    #[test]
    fn a_clip_the_index_lists_as_additive_is_marked_additive() {
        let root = tempfile::tempdir().unwrap();
        let mut catalog = catalog(&root);
        let found = AnimPathResolver::new(&mut catalog, &[]).clip(r"Animations\Common\Aim.hkt");
        assert_eq!(found.unwrap().additive, Some(AdditiveMode::Parent));
    }

    #[test]
    fn an_unknown_clip_is_none_and_no_failure() {
        let root = tempfile::tempdir().unwrap();
        let mut catalog = catalog(&root);
        let found = AnimPathResolver::new(&mut catalog, &[]).clip(r"Animations\Nowhere\Fire.hkt");
        assert!(found.is_none());
        assert_eq!(catalog.failures().len(), 0, "{:?}", catalog.failures());
    }

    #[test]
    fn a_listed_clip_that_cannot_be_loaded_or_bound_is_none_and_reported_once() {
        let root = tempfile::tempdir().unwrap();
        let mut catalog = catalog(&root);
        for raw in [r"Animations\Common\Gone.hkt", r"Animations\Common\Tail.hkt"] {
            for _ in 0..2 {
                assert!(AnimPathResolver::new(&mut catalog, &[]).clip(raw).is_none());
            }
        }
        let reported: Vec<_> = catalog.failures().iter().map(|f| f.clip.as_str()).collect();
        assert_eq!(reported, ["Common/Gone", UNBINDABLE]);
    }

    #[test]
    fn a_clip_is_bound_once_and_shared_between_resolvers() {
        let root = tempfile::tempdir().unwrap();
        let mut catalog = catalog(&root);
        let first = AnimPathResolver::new(&mut catalog, &[])
            .clip(r"Animations\Generic\Fire.hkt")
            .unwrap();
        let second = AnimPathResolver::new(&mut catalog, &[])
            .clip(r"Animations\Generic\Fire.hkt")
            .unwrap();
        assert!(Arc::ptr_eq(&first.clip, &second.clip));
    }
}
