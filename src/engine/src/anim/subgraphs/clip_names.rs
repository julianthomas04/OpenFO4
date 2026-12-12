use std::collections::{HashMap, HashSet};

use crate::anim::character_assets::ClipPackEntry;

/// The clip names of a converted character folder, and how a graph's authored clip name finds
/// its clip there.
///
/// Converted names are paths below the unit's animation folder without extension, e.g.
/// `Folder/Clip`. A graph names its clips as `Animations\Folder\Clip.hkt`, where `Folder` is a
/// generic default. The subgraph's animation paths redirect that: each path, in order, is a
/// folder searched for a clip of the same file name, and the authored folder is the last resort.
/// Matching ignores case and the slash direction.
#[derive(Debug, Default)]
pub struct ClipNames {
    animations_root: String,
    by_key: HashMap<String, String>,
    additive: HashSet<String>,
}

impl ClipNames {
    /// `animations_root` is the animation path of the unit the packs were converted from (as in
    /// the race data, e.g. `Actors\Unit\Animations`); animation paths outside it name clips of
    /// another unit and are skipped.
    pub fn from_packs(animations_root: &str, packs: &[ClipPackEntry]) -> Self {
        let mut by_key = HashMap::new();
        let mut additive = HashSet::new();
        for pack in packs {
            for clip in &pack.clips {
                by_key
                    .entry(normalize(clip))
                    .or_insert_with(|| clip.clone());
            }
            additive.extend(pack.additive_clips.iter().cloned());
        }
        Self {
            animations_root: normalize_folder(animations_root),
            by_key,
            additive,
        }
    }

    /// The converted name of the clip a graph's `raw_animation_name` stands for under
    /// `anim_paths`, or `None` when no converted clip does.
    pub fn resolve(&self, raw_animation_name: &str, anim_paths: &[String]) -> Option<&str> {
        let authored = normalize(raw_animation_name);
        let authored = authored
            .strip_prefix("animations/")
            .unwrap_or(&authored)
            .to_owned();
        let file = authored.rsplit('/').next().unwrap_or(&authored);
        anim_paths
            .iter()
            .filter_map(|path| self.folder_below_root(path))
            .map(|folder| {
                if folder.is_empty() {
                    file.to_owned()
                } else {
                    format!("{folder}/{file}")
                }
            })
            .chain(std::iter::once(authored.clone()))
            .find_map(|key| self.by_key.get(&key))
            .map(String::as_str)
    }

    /// Whether the converter marked the clip (by converted name) as additive.
    pub fn is_additive(&self, converted_name: &str) -> bool {
        self.additive.contains(converted_name)
    }

    fn folder_below_root(&self, anim_path: &str) -> Option<String> {
        below_folder(&normalize_folder(anim_path), &self.animations_root).map(str::to_owned)
    }
}

pub(super) fn canonical(name: &str) -> String {
    name.replace('\\', "/").to_lowercase()
}

pub(super) fn normalize_folder(path: &str) -> String {
    canonical(path).trim_end_matches('/').to_owned()
}

/// The part of the normalized `path` below the normalized `folder` (empty for the folder
/// itself), or `None` when `path` lies outside it.
pub(super) fn below_folder<'p>(path: &'p str, folder: &str) -> Option<&'p str> {
    match path.strip_prefix(folder)? {
        "" => Some(""),
        below => below.strip_prefix('/'),
    }
}

/// Lower case, forward slashes and no extension on the last component.
pub(super) fn normalize(name: &str) -> String {
    let name = canonical(name);
    let (folder, file) = name.rsplit_once('/').unwrap_or(("", &name));
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if folder.is_empty() {
        stem.to_owned()
    } else {
        format!("{folder}/{stem}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = r"Unit\Animations";

    fn pack(clips: &[&str], additive: &[&str]) -> ClipPackEntry {
        ClipPackEntry {
            file: "Pack.anims.glb".to_owned(),
            clips: clips.iter().map(|c| (*c).to_owned()).collect(),
            additive_clips: additive.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn paths(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    fn names() -> ClipNames {
        ClipNames::from_packs(
            ROOT,
            &[pack(
                &[
                    "Generic/Idle",
                    "Generic/Fire",
                    "Special/Fire",
                    "Special/Sub/Fire",
                    "Common/Idle",
                    "Common/Reload",
                    "RootClip",
                ],
                &["Common/Reload"],
            )],
        )
    }

    #[test]
    fn an_animation_path_redirects_the_authored_folder() {
        let names = names();
        let resolved = names.resolve(
            r"Animations\Generic\Fire.hkt",
            &paths(&[r"Unit\Animations\Special"]),
        );
        assert_eq!(resolved, Some("Special/Fire"));
    }

    #[test]
    fn the_first_animation_path_holding_the_file_wins() {
        let order = paths(&[r"Unit\Animations\Special\Sub", r"Unit\Animations\Special"]);
        assert_eq!(
            names().resolve(r"Animations\Generic\Fire.hkt", &order),
            Some("Special/Sub/Fire")
        );
        let reversed = paths(&[r"Unit\Animations\Special", r"Unit\Animations\Special\Sub"]);
        assert_eq!(
            names().resolve(r"Animations\Generic\Fire.hkt", &reversed),
            Some("Special/Fire")
        );
    }

    #[test]
    fn a_path_lacking_the_file_falls_through_to_the_next_path() {
        let order = paths(&[r"Unit\Animations\Special", r"Unit\Animations\Common"]);
        assert_eq!(
            names().resolve(r"Animations\Generic\Reload.hkt", &order),
            Some("Common/Reload")
        );
    }

    #[test]
    fn the_authored_folder_is_the_last_resort() {
        let order = paths(&[r"Unit\Animations\Special"]);
        assert_eq!(
            names().resolve(r"Animations\Generic\Idle.hkt", &order),
            Some("Generic/Idle")
        );
        assert_eq!(
            names().resolve(r"Animations\Generic\Idle.hkt", &[]),
            Some("Generic/Idle")
        );
    }

    #[test]
    fn a_clip_nowhere_to_be_found_is_none() {
        assert_eq!(
            names().resolve(
                r"Animations\Generic\Missing.hkt",
                &paths(&[r"Unit\Animations\Special"])
            ),
            None
        );
    }

    #[test]
    fn matching_ignores_case_slash_direction_and_extension() {
        let order = paths(&["unit/animations/SPECIAL/"]);
        assert_eq!(
            names().resolve("animations/generic/FIRE.HKX", &order),
            Some("Special/Fire")
        );
    }

    #[test]
    fn the_animation_folder_itself_is_searchable() {
        assert_eq!(
            names().resolve(r"Animations\Generic\RootClip.hkt", &paths(&[ROOT])),
            Some("RootClip")
        );
    }

    #[test]
    fn paths_of_another_unit_are_ignored() {
        let foreign = paths(&[r"Other\Animations\Special", r"Unit\AnimationsExtra\Special"]);
        assert_eq!(
            names().resolve(r"Animations\Generic\Fire.hkt", &foreign),
            Some("Generic/Fire")
        );
    }

    #[test]
    fn additive_clips_are_those_the_index_lists() {
        let names = names();
        assert!(names.is_additive("Common/Reload"));
        assert!(!names.is_additive("Common/Idle"));
    }
}
