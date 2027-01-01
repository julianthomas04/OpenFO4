//! Caller-supplied lookups: animation names to bound clips, and behavior names to behavior files.
//! The interpreter itself does no asset IO.

use std::sync::Arc;

use super::format::BehaviorFile;
use crate::anim::binding::ClipBinding;
use crate::anim::clip::Clip;
use crate::anim::pose_ops::AdditiveMode;

#[derive(Clone, Debug)]
pub struct BoundClip {
    pub clip: Arc<Clip>,
    pub binding: Arc<ClipBinding>,
    /// `Some` when the clip stores deltas to apply on top of another pose, in the order its blend
    /// hint gives (see the pack index's `clipBlendHints` and `additiveClips`).
    pub additive: Option<AdditiveMode>,
}

/// Resolves the raw animation file name of a clip generator (as authored, e.g.
/// `Animations\Player\WalkForward.hkx`) to a clip bound to the behavior's skeleton.
pub trait ClipSource {
    fn clip(&mut self, raw_animation_name: &str) -> Option<BoundClip>;
}

/// Resolves the raw behavior file name of a behavior reference to its converted file.
///
/// `referrer` is the [`identity`](Self::identity) of the graph file that holds the reference, or
/// `None` for a request no graph file makes (a character's root behavior, a sub-graph row).
pub trait BehaviorResolver {
    fn behavior(
        &mut self,
        referrer: Option<&str>,
        raw_behavior_name: &str,
    ) -> Option<Arc<BehaviorFile>>;

    /// What the request names, whatever its spelling: two requests that resolve to one file have
    /// one identity, and the same name in two units, which hold different files, has two. Keys
    /// anything kept per graph, such as a compiled graph or a warning about it.
    fn identity(&self, referrer: Option<&str>, raw_behavior_name: &str) -> String;
}
