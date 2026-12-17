//! The clips of an object's model as a graph's sequence generators find them.

use std::collections::HashMap;
use std::sync::Arc;

use crate::anim::behavior::{BoundClip, ClipSource};
use crate::anim::clip::{Clip, ClipError, Marker};
use crate::anim::rig::AnimationRig;

/// The next representable f32 above `value` minus `value`: how far a marker can sit past the end
/// through rounding alone. The importer computes a marker's time and the clip's duration as
/// `key_time - start` and `stop - start` from the same decoded floats, so a text key authored at
/// the stop time comes out equal; one authored one step above it (or a decimal that rounds that
/// way) comes out one step above, which is the most rounding explains.
fn one_step_above(value: f32) -> f32 {
    f32::from_bits(value.to_bits() + 1) - value
}

/// A marker that lies past the clip's end by more than rounding explains: it never fires.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct StrayMarker {
    pub text: String,
    pub time: f32,
}

/// `clip` with every marker that sits at most one float step past its end moved onto the end,
/// and the markers further past it, which stay where they are and never fire.
pub(super) fn reconcile_markers(clip: &Clip) -> Result<(Clip, Vec<StrayMarker>), ClipError> {
    let duration = clip.duration();
    let rounding = one_step_above(duration);
    let mut stray = Vec::new();
    let markers = clip
        .markers()
        .iter()
        .map(|marker| {
            let excess = marker.time - duration;
            if excess > rounding {
                stray.push(StrayMarker {
                    text: marker.text.clone(),
                    time: marker.time,
                });
            }
            let at_end = excess > 0.0 && excess <= rounding;
            Marker {
                time: if at_end { duration } else { marker.time },
                text: marker.text.clone(),
            }
        })
        .collect();
    let reconciled = Clip::new(
        clip.name().to_owned(),
        duration,
        clip.cycle(),
        clip.tracks().to_vec(),
        markers,
    )?;
    Ok((reconciled, stray))
}

/// The clips of a model, found by sequence name the way the rig finds a clip by name: without
/// regard to ASCII case. Cheap to clone; clones share the clips.
#[derive(Clone)]
pub struct RigClips {
    by_name: Arc<HashMap<String, BoundClip>>,
}

impl RigClips {
    /// Reports every marker that lies past its clip's end, naming `model`.
    pub fn new(rig: &AnimationRig, model: &str) -> Self {
        let mut by_name = HashMap::new();
        for (index, clip) in rig.asset.clips.iter().enumerate() {
            let clip = match reconcile_markers(clip) {
                Ok((reconciled, stray)) => {
                    for marker in &stray {
                        tracing::warn!(
                            "object graphs: {model}: sequence '{}' has the text key '{}' at {} s, past its end at {} s; it never fires",
                            clip.name(),
                            marker.text,
                            marker.time,
                            clip.duration()
                        );
                    }
                    reconciled
                }
                Err(error) => {
                    tracing::error!(
                        "object graphs: {model}: sequence '{}' keeps its text keys as they are: {error}",
                        clip.name()
                    );
                    clip.clone()
                }
            };
            by_name
                .entry(clip.name().to_ascii_lowercase())
                .or_insert_with(|| BoundClip {
                    clip: Arc::new(clip),
                    binding: Arc::new(rig.binding(index).clone()),
                    additive: None,
                });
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

    fn clip_with(marker_time: f32) -> Clip {
        held_clip(
            "Opening",
            DURATION,
            1.0,
            Cycle::Clamp,
            vec![marker(marker_time, "TransitionComplete")],
        )
    }

    #[test]
    fn a_marker_one_float_step_past_the_end_counts_as_the_end() {
        let one_step = f32::from_bits(DURATION.to_bits() + 1);

        let (clip, stray) = reconcile_markers(&clip_with(one_step)).unwrap();

        assert_eq!(clip.markers()[0].time, DURATION);
        assert_eq!(stray, []);
    }

    #[test]
    fn a_marker_two_float_steps_past_the_end_is_reported_and_left_alone() {
        let two_steps = f32::from_bits(DURATION.to_bits() + 2);

        let (clip, stray) = reconcile_markers(&clip_with(two_steps)).unwrap();

        assert_eq!(clip.markers()[0].time, two_steps);
        assert_eq!(
            stray,
            [StrayMarker {
                text: "TransitionComplete".to_owned(),
                time: two_steps
            }]
        );
    }

    #[test]
    fn markers_at_or_before_the_end_are_untouched() {
        let (at_end, stray) = reconcile_markers(&clip_with(DURATION)).unwrap();
        let (before, _) = reconcile_markers(&clip_with(1.0)).unwrap();

        assert_eq!(at_end.markers()[0].time, DURATION);
        assert_eq!(before.markers()[0].time, 1.0);
        assert_eq!(stray, []);
    }

    #[test]
    fn the_clips_a_graph_finds_have_their_rounded_markers_on_the_end() {
        let one_step = f32::from_bits(DURATION.to_bits() + 1);
        let rig = rig_of(vec![clip_with(one_step)]);

        let bound = RigClips::new(&rig, "pod").clip("OPENING").unwrap();

        assert_eq!(bound.clip.markers()[0].time, DURATION);
    }

    #[test]
    fn clips_are_found_by_name_without_regard_to_case_and_shared_between_clones() {
        let rig = rig_of(vec![clip_with(1.0)]);
        let mut first = RigClips::new(&rig, "pod");
        let mut second = first.clone();

        let a = first.clip("oPeNiNg").unwrap();
        let b = second.clip("Opening").unwrap();

        assert!(Arc::ptr_eq(&a.clip, &b.clip));
        assert!(first.clip("Closing").is_none());
    }
}
