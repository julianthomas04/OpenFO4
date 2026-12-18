//! The clips of an object's model as a graph's sequence generators find them.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use crate::anim::behavior::{BoundClip, ClipSource};
use crate::anim::clip::{Clip, Marker};
use crate::anim::rig::AnimationRig;

/// Where a text key lies outside its clip: it is never crossed, so it never fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outside {
    BeforeStart,
    PastEnd,
}

/// The markers of `clip` that lie outside its time span. The importer snaps a key that is one
/// float step past the stop time onto the end, so any marker past the end is further out than
/// rounding explains.
pub(super) fn stray_markers(clip: &Clip) -> Vec<(&Marker, Outside)> {
    clip.markers()
        .iter()
        .filter_map(|marker| {
            if marker.time < 0.0 {
                Some((marker, Outside::BeforeStart))
            } else if marker.time > clip.duration() {
                Some((marker, Outside::PastEnd))
            } else {
                None
            }
        })
        .collect()
}

/// The clips of a model, found by sequence name the way the rig finds a clip by name: without
/// regard to ASCII case. Cheap to clone; clones share the clips.
#[derive(Clone)]
pub struct RigClips {
    by_name: Arc<HashMap<String, BoundClip>>,
}

impl RigClips {
    /// Reports, naming `model`, every marker outside its clip's span and every clip whose name
    /// another clip already took without regard to case.
    pub fn new(rig: &AnimationRig, model: &str) -> Self {
        let mut by_name: HashMap<String, BoundClip> = HashMap::new();
        for (index, clip) in rig.asset.clips.iter().enumerate() {
            for (marker, outside) in stray_markers(clip) {
                let place = match outside {
                    Outside::BeforeStart => "before its start at 0 s",
                    Outside::PastEnd => "past its end",
                };
                tracing::warn!(
                    "object graphs: {model}: sequence '{}' has the text key '{}' at {} s, {place} (end at {} s); it never fires",
                    clip.name(),
                    marker.text,
                    marker.time,
                    clip.duration()
                );
            }
            match by_name.entry(clip.name().to_ascii_lowercase()) {
                Entry::Vacant(slot) => {
                    slot.insert(BoundClip {
                        clip: Arc::new(clip.clone()),
                        binding: Arc::new(rig.binding(index).clone()),
                        additive: None,
                    });
                }
                Entry::Occupied(taken) => tracing::warn!(
                    "object graphs: {model}: sequences '{}' and '{}' differ only in case; a graph finds the first",
                    taken.get().clip.name(),
                    clip.name()
                ),
            }
        }
        Self {
            by_name: Arc::new(by_name),
        }
    }
}

impl ClipSource for RigClips {
    fn clip(&mut self, raw_animation_name: &str) -> Option<BoundClip> {
        self.by_name
            .get(&raw_animation_name.to_ascii_lowercase())
            .cloned()
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "marker times are copied or set to the duration exactly"
)]
mod tests {
    use super::*;
    use crate::anim::behavior::tests::{held_clip, marker};
    use crate::anim::clip::Cycle;
    use crate::anim::object_graph::test_support::rig_of;

    const DURATION: f32 = 5.3333;

    fn clip_with(markers: Vec<Marker>) -> Clip {
        held_clip("Opening", DURATION, 1.0, Cycle::Clamp, markers)
    }

    #[test]
    fn a_marker_past_the_end_or_before_the_start_is_stray_and_one_on_the_edges_is_not() {
        let clip = clip_with(vec![
            marker(-0.5, "early"),
            marker(0.0, "start"),
            marker(DURATION, "end"),
            marker(DURATION.next_up(), "late"),
        ]);

        let stray: Vec<_> = stray_markers(&clip)
            .into_iter()
            .map(|(marker, outside)| (marker.text.as_str(), outside))
            .collect();

        assert_eq!(
            stray,
            [("early", Outside::BeforeStart), ("late", Outside::PastEnd)]
        );
    }

    #[test]
    fn clips_are_found_by_name_without_regard_to_case_and_shared_between_clones() {
        let rig = rig_of(vec![clip_with(vec![marker(1.0, "key")])]);
        let mut first = RigClips::new(&rig, "pod");
        let mut second = first.clone();

        let a = first.clip("oPeNiNg").unwrap();
        let b = second.clip("Opening").unwrap();

        assert!(Arc::ptr_eq(&a.clip, &b.clip));
        assert!(first.clip("Closing").is_none());
    }

    #[test]
    fn of_two_clips_named_alike_but_for_case_the_first_is_found() {
        let first = held_clip("Opening", 1.0, 1.0, Cycle::Clamp, vec![]);
        let second = held_clip("opening", 2.0, 2.0, Cycle::Clamp, vec![]);
        let rig = rig_of(vec![first, second]);

        let found = RigClips::new(&rig, "pod").clip("OPENING").unwrap();

        assert_eq!(found.clip.duration(), 1.0);
    }
}
