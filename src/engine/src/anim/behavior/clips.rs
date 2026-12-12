//! Caller-supplied lookups: animation names to bound clips, and behavior names to behavior files.
//! The interpreter itself does no asset IO.

use std::sync::Arc;

use super::format::BehaviorFile;
use crate::anim::binding::ClipBinding;
use crate::anim::clip::Clip;

#[derive(Clone, Debug)]
pub struct BoundClip {
    pub clip: Arc<Clip>,
    pub binding: Arc<ClipBinding>,
    /// The clip stores deltas to apply on top of another pose (`additiveClips` of the pack index).
    pub additive: bool,
}

/// Resolves the raw animation file name of a clip generator (as authored, e.g.
/// `Animations\Player\WalkForward.hkx`) to a clip bound to the behavior's skeleton.
pub trait ClipSource {
    fn clip(&mut self, raw_animation_name: &str) -> Option<BoundClip>;
}

/// Resolves the raw behavior file name of a behavior reference to its converted file.
pub trait BehaviorResolver {
    fn behavior(&mut self, raw_behavior_name: &str) -> Option<Arc<BehaviorFile>>;
}
