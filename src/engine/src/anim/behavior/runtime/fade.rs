//! Cross-fades between the children of a state machine or selector. Each layer fades in over the
//! layers below it; once a layer is fully in, everything below it is dropped.
//!
//! A layer normally shows its child as the graph runs it in place. A state that blends into itself
//! leaves its running instance in the layer below, as an `I` its owner runs aside, while a
//! restarted instance fades in above it. Instances whose layers are dropped are retired: the owner
//! collects them with [`FadeStack::take_retired`] to end them.

use crate::anim::behavior::format::{BlendCurve, EffectEventMode};
use crate::anim::pose_ops::Crossfade;

#[derive(Clone, Copy, Debug)]
pub(in crate::anim::behavior) struct FadeSpec {
    pub duration: f32,
    pub curve: BlendCurve,
    pub event_mode: EffectEventMode,
}

#[derive(Clone, Debug)]
struct Layer<I> {
    target: usize,
    fade: Option<(Crossfade, BlendCurve)>,
    event_mode: EffectEventMode,
    /// The earlier instance of `target` a self-transition left; `None` for the one run in place.
    instance: Option<I>,
}

impl<I> Layer<I> {
    fn in_place(target: usize) -> Self {
        Self {
            target,
            fade: None,
            event_mode: EffectEventMode::ProcessAll,
            instance: None,
        }
    }

    fn fading_in(target: usize, spec: FadeSpec) -> Self {
        Self {
            target,
            fade: Some((Crossfade::new(spec.duration), spec.curve)),
            event_mode: spec.event_mode,
            instance: None,
        }
    }

    fn weight(&self) -> f32 {
        match &self.fade {
            None => 1.0,
            Some((fade, curve)) => shape(*curve, fade.weight()),
        }
    }
}

pub(super) fn shape(curve: BlendCurve, t: f32) -> f32 {
    match curve {
        BlendCurve::Linear => t,
        // Other curves were reported at load and are blended as smooth.
        BlendCurve::Smooth | BlendCurve::LinearToSmooth | BlendCurve::SmoothToLinear => {
            t * t * (3.0 - 2.0 * t)
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::anim::behavior) struct FadeStack<I> {
    layers: Vec<Layer<I>>,
    retired: Vec<I>,
}

impl<I> Default for FadeStack<I> {
    fn default() -> Self {
        Self {
            layers: Vec::new(),
            retired: Vec::new(),
        }
    }
}

impl<I> FadeStack<I> {
    pub fn clear(&mut self) {
        let dropped = self.layers.drain(..).filter_map(|layer| layer.instance);
        self.retired.extend(dropped);
    }

    /// Shows `target` alone.
    pub fn reset(&mut self, target: usize) {
        self.clear();
        self.layers.push(Layer::in_place(target));
    }

    /// Whether more than one child shows: a fade is still running.
    pub fn is_blending(&self) -> bool {
        self.layers.len() > 1
    }

    /// The child being faded to, or shown alone.
    pub fn current(&self) -> Option<usize> {
        self.layers.last().map(|layer| layer.target)
    }

    /// Fades to `target` over the current layers; at most `max_layers` stay, oldest dropped first.
    pub fn push(&mut self, target: usize, spec: Option<FadeSpec>, max_layers: usize) {
        let Some(spec) = spec.filter(|spec| spec.duration > 0.0) else {
            self.reset(target);
            return;
        };
        if self.layers.is_empty() {
            self.reset(target);
            return;
        }
        let replaced = self.layers.extract_if(.., |layer| layer.target == target);
        self.retired
            .extend(replaced.filter_map(|layer| layer.instance));
        self.layers.push(Layer::fading_in(target, spec));
        self.limit(max_layers);
        self.settle();
    }

    /// Leaves `running`, the instance the current child ran in, in the top layer and fades a
    /// restarted instance of the same child in over it. Without a current child `running` is
    /// retired at once.
    pub fn push_restarted(&mut self, running: I, spec: FadeSpec, max_layers: usize) {
        let Some(top) = self.layers.last_mut() else {
            self.retired.push(running);
            return;
        };
        if let Some(earlier) = top.instance.replace(running) {
            self.retired.push(earlier);
        }
        let target = top.target;
        self.layers.push(Layer::fading_in(target, spec));
        self.limit(max_layers);
        self.settle();
    }

    pub fn advance(&mut self, dt: f32) {
        for layer in &mut self.layers {
            if let Some((fade, _)) = &mut layer.fade {
                fade.advance(dt);
            }
        }
        self.settle();
    }

    /// Drops the layers of earlier instances, which end with their owner.
    pub fn release_instances(&mut self) {
        let released = self.layers.extract_if(.., |layer| layer.instance.is_some());
        self.retired
            .extend(released.filter_map(|layer| layer.instance));
        self.settle();
    }

    /// The instances whose layers were dropped since the last call.
    pub fn take_retired(&mut self) -> Vec<I> {
        std::mem::take(&mut self.retired)
    }

    /// Takes the earlier instance layer `layer` shows, to be run aside and given back with
    /// [`Self::put_instance`]; `None` for a layer run in place.
    pub fn take_instance(&mut self, layer: usize) -> Option<I> {
        self.layers.get_mut(layer)?.instance.take()
    }

    pub fn put_instance(&mut self, layer: usize, instance: I) {
        match self.layers.get_mut(layer) {
            Some(slot) => slot.instance = Some(instance),
            None => self.retired.push(instance),
        }
    }

    fn limit(&mut self, max_layers: usize) {
        let excess = self.layers.len().saturating_sub(max_layers.max(1));
        let dropped = self
            .layers
            .drain(..excess)
            .filter_map(|layer| layer.instance);
        self.retired.extend(dropped);
    }

    /// Drops every layer under the topmost fully faded-in one, which becomes the base.
    fn settle(&mut self) {
        if let Some(complete) = self.layers.iter().rposition(|layer| layer.weight() >= 1.0) {
            let dropped = self
                .layers
                .drain(..complete)
                .filter_map(|layer| layer.instance);
            self.retired.extend(dropped);
        }
        if let Some(base) = self.layers.first_mut() {
            base.fade = None;
        }
    }

    /// Writes the effective blend weight of each layer's target into `out`, bottom first; the
    /// weights sum to 1.
    pub fn weights_into(&self, out: &mut Vec<(usize, f32)>) {
        out.clear();
        let mut remaining = 1.0;
        for layer in self.layers.iter().rev() {
            let weight = layer.weight() * remaining;
            remaining -= weight;
            out.push((layer.target, weight));
        }
        out.reverse();
    }

    /// Writes each layer's target with whether its events and annotations count into `out`,
    /// bottom first: a fading-in layer with `ignoreToGenerator` does not, and neither does
    /// anything below a layer with `ignoreFromGenerator`.
    pub fn targets_with_output_into(&self, out: &mut Vec<(usize, bool)>) {
        out.clear();
        let below_ignored = self.layers.iter().rposition(|layer| {
            layer.fade.is_some() && layer.event_mode == EffectEventMode::IgnoreFromGenerator
        });
        out.extend(self.layers.iter().enumerate().map(|(index, layer)| {
            let ignored_as_to =
                layer.fade.is_some() && layer.event_mode == EffectEventMode::IgnoreToGenerator;
            let ignored_as_from = below_ignored.is_some_and(|top| index < top);
            (layer.target, !ignored_as_to && !ignored_as_from)
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl<I> FadeStack<I> {
        fn weights(&self) -> Vec<(usize, f32)> {
            let mut out = Vec::new();
            self.weights_into(&mut out);
            out
        }

        fn targets(&self) -> impl Iterator<Item = usize> + '_ {
            self.layers.iter().map(|layer| layer.target)
        }

        fn targets_with_output(&self) -> Vec<(usize, bool)> {
            let mut out = Vec::new();
            self.targets_with_output_into(&mut out);
            out
        }
    }

    fn linear(duration: f32) -> FadeSpec {
        FadeSpec {
            duration,
            curve: BlendCurve::Linear,
            event_mode: EffectEventMode::ProcessAll,
        }
    }

    #[test]
    fn a_fade_ramps_the_new_layer_in_and_then_drops_the_old_one() {
        let mut stack = FadeStack::<u32>::default();
        stack.reset(0);
        stack.push(1, Some(linear(1.0)), 4);
        stack.advance(0.25);
        assert_eq!(stack.weights(), [(0, 0.75), (1, 0.25)]);
        stack.advance(1.0);
        assert_eq!(stack.weights(), [(1, 1.0)]);
    }

    #[test]
    fn a_zero_duration_switches_immediately() {
        let mut stack = FadeStack::<u32>::default();
        stack.reset(0);
        stack.push(1, Some(linear(0.0)), 4);
        assert_eq!(stack.weights(), [(1, 1.0)]);
    }

    #[test]
    fn the_oldest_layers_go_when_the_limit_is_reached() {
        let mut stack = FadeStack::<u32>::default();
        stack.reset(0);
        stack.push(1, Some(linear(1.0)), 2);
        stack.push(2, Some(linear(1.0)), 2);
        assert_eq!(stack.targets().collect::<Vec<_>>(), [1, 2]);
        let total: f32 = stack.weights().iter().map(|(_, weight)| weight).sum();
        assert!((total - 1.0).abs() < 1e-6);
    }

    #[test]
    fn smooth_curve_eases_the_weight() {
        let mut stack = FadeStack::<u32>::default();
        stack.reset(0);
        stack.push(
            1,
            Some(FadeSpec {
                duration: 1.0,
                curve: BlendCurve::Smooth,
                event_mode: EffectEventMode::ProcessAll,
            }),
            4,
        );
        stack.advance(0.25);
        let to = stack.weights()[1].1;
        assert!((to - 0.15625).abs() < 1e-6, "{to}");
    }

    #[test]
    fn event_modes_silence_the_from_or_to_layers() {
        let mut stack = FadeStack::<u32>::default();
        stack.reset(0);
        stack.push(
            1,
            Some(FadeSpec {
                duration: 1.0,
                curve: BlendCurve::Linear,
                event_mode: EffectEventMode::IgnoreFromGenerator,
            }),
            4,
        );
        assert_eq!(stack.targets_with_output(), [(0, false), (1, true)]);
        stack.push(
            2,
            Some(FadeSpec {
                duration: 1.0,
                curve: BlendCurve::Linear,
                event_mode: EffectEventMode::IgnoreToGenerator,
            }),
            4,
        );
        assert_eq!(
            stack.targets_with_output(),
            [(0, false), (1, true), (2, false)]
        );
    }

    #[test]
    fn a_restarted_child_fades_in_over_its_earlier_instance_which_retires_once_it_is_in() {
        let mut stack = FadeStack::default();
        stack.reset(0);
        stack.push_restarted("earlier", linear(1.0), 4);
        stack.advance(0.25);
        assert_eq!(stack.weights(), [(0, 0.75), (0, 0.25)]);
        assert_eq!(stack.take_instance(0), Some("earlier"));
        assert_eq!(stack.take_instance(1), None);
        stack.put_instance(0, "earlier");
        assert_eq!(stack.take_retired(), Vec::<&str>::new());

        stack.advance(1.0);
        assert_eq!(stack.weights(), [(0, 1.0)]);
        assert_eq!(stack.take_retired(), ["earlier"]);
    }

    #[test]
    fn earlier_instances_retire_with_their_layers() {
        let mut stack = FadeStack::default();
        stack.reset(0);
        stack.push_restarted("first", linear(1.0), 4);
        stack.push(1, Some(linear(1.0)), 4);
        stack.push(0, Some(linear(1.0)), 4);
        assert_eq!(
            stack.take_retired(),
            ["first"],
            "fading to 0 again replaces its layers"
        );

        stack.push_restarted("second", linear(1.0), 2);
        assert_eq!(stack.targets().collect::<Vec<_>>(), [0, 0]);
        stack.release_instances();
        assert_eq!(stack.targets().collect::<Vec<_>>(), [0]);
        assert_eq!(stack.take_retired(), ["second"]);
    }
}
