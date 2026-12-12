use std::collections::HashMap;
use std::sync::Arc;

use super::clip_names::ClipNames;
use crate::anim::behavior::BoundClip;
use crate::anim::binding::ClipBinding;
use crate::anim::clip_library::ClipLibrary;
use crate::anim::skeleton::Skeleton;

/// A clip the converter lists that could not be loaded or bound to the skeleton.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipFailure {
    pub clip: String,
    pub reason: String,
}

/// The converted clips of one character folder, bound to the skeleton the graphs drive. Each
/// clip is read and bound once, however many subgraphs ask for it.
pub struct ClipCatalog {
    library: ClipLibrary,
    skeleton: Arc<Skeleton>,
    names: ClipNames,
    bound: HashMap<String, Option<BoundClip>>,
    failures: Vec<ClipFailure>,
}

impl ClipCatalog {
    /// `animations_root` is the animation path of the unit the library was converted from, as
    /// the race's animation paths spell it (see [`ClipNames::from_packs`]).
    pub fn new(library: ClipLibrary, skeleton: Arc<Skeleton>, animations_root: &str) -> Self {
        let names = ClipNames::from_packs(animations_root, library.packs());
        Self {
            library,
            skeleton,
            names,
            bound: HashMap::new(),
            failures: Vec::new(),
        }
    }

    pub fn names(&self) -> &ClipNames {
        &self.names
    }

    /// Clips that are listed but could not be used, each reported once.
    pub fn failures(&self) -> &[ClipFailure] {
        &self.failures
    }

    /// The clip listed under the converted name `name`, loaded on first use. `None` when it
    /// cannot be loaded or bound; the reason is logged and kept in [`Self::failures`].
    pub fn bound(&mut self, name: &str) -> Option<BoundClip> {
        if let Some(known) = self.bound.get(name) {
            return known.clone();
        }
        let loaded = self.load(name);
        self.bound.insert(name.to_owned(), loaded.clone());
        loaded
    }

    fn load(&mut self, name: &str) -> Option<BoundClip> {
        let result = self
            .library
            .clip(name)
            .map_err(|error| error.to_string())
            .and_then(|clip| {
                let binding = ClipBinding::resolve(clip, &self.skeleton)
                    .map_err(|error| error.to_string())?;
                Ok((clip.clone(), binding))
            });
        match result {
            Ok((clip, binding)) => Some(BoundClip {
                clip: Arc::new(clip),
                binding: Arc::new(binding),
                additive: self.names.is_additive(name),
            }),
            Err(reason) => {
                tracing::warn!("clip '{name}' is unusable: {reason}");
                self.failures.push(ClipFailure {
                    clip: name.to_owned(),
                    reason,
                });
                None
            }
        }
    }
}
