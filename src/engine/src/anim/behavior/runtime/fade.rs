//! Cross-fades between the children of a state machine or selector. Each layer fades in over the
//! layers below it; once a layer is fully in, everything below it is dropped.

use crate::anim::behavior::format::{BlendCurve, EffectEventMode};
use crate::anim::pose_ops::Crossfade;

#[derive(Clone, Copy, Debug)]
pub(in crate::anim::behavior) struct FadeSpec {
    pub duration: f32,
    pub curve: BlendCurve,
    pub event_mode: EffectEventMode,
}

#[derive(Clone, Debug)]
struct Layer {
    target: usize,
    fade: Option<(Crossfade, BlendCurve)>,
    event_mode: EffectEventMode,
}

impl Layer {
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

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct FadeStack {
    layers: Vec<Layer>,
}

impl FadeStack {
    pub fn clear(&mut self) {
        self.layers.clear();
    }

    /// Shows `target` alone.
    pub fn reset(&mut self, target: usize) {
        self.layers.clear();
        self.layers.push(Layer {
            target,
            fade: None,
            event_mode: EffectEventMode::ProcessAll,
        });
    }

    /// Whether `target` is shown, or still fading in or out.
    pub fn contains(&self, target: usize) -> bool {
        self.layers.iter().any(|layer| layer.target == target)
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
        self.layers.retain(|layer| layer.target != target);
        self.layers.push(Layer {
            target,
            fade: Some((Crossfade::new(spec.duration), spec.curve)),
            event_mode: spec.event_mode,
        });
        let excess = self.layers.len().saturating_sub(max_layers.max(1));
        self.layers.drain(..excess);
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

    /// Drops every layer under the topmost fully faded-in one, which becomes the base.
    fn settle(&mut self) {
        if let Some(complete) = self.layers.iter().rposition(|layer| layer.weight() >= 1.0) {
            self.layers.drain(..complete);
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

    /// Writes each target with whether its events and annotations count into `out`: a fading-in
    /// layer with `ignoreToGenerator` does not, and neither does anything below a layer with
    /// `ignoreFromGenerator`.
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

    impl FadeStack {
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
        let mut stack = FadeStack::default();
        stack.reset(0);
        stack.push(1, Some(linear(1.0)), 4);
        stack.advance(0.25);
        assert_eq!(stack.weights(), [(0, 0.75), (1, 0.25)]);
        stack.advance(1.0);
        assert_eq!(stack.weights(), [(1, 1.0)]);
    }

    #[test]
    fn a_zero_duration_switches_immediately() {
        let mut stack = FadeStack::default();
        stack.reset(0);
        stack.push(1, Some(linear(0.0)), 4);
        assert_eq!(stack.weights(), [(1, 1.0)]);
    }

    #[test]
    fn the_oldest_layers_go_when_the_limit_is_reached() {
        let mut stack = FadeStack::default();
        stack.reset(0);
        stack.push(1, Some(linear(1.0)), 2);
        stack.push(2, Some(linear(1.0)), 2);
        assert_eq!(stack.targets().collect::<Vec<_>>(), [1, 2]);
        let total: f32 = stack.weights().iter().map(|(_, weight)| weight).sum();
        assert!((total - 1.0).abs() < 1e-6);
    }

    #[test]
    fn smooth_curve_eases_the_weight() {
        let mut stack = FadeStack::default();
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
        let mut stack = FadeStack::default();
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
}
