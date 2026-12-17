//! The drop shadow of text, shared by the HUD and the menus drawn with egui: a native-engine
//! static that no movie stores, taken from measurements of the original game (see [`ALPHA`] and
//! [`TEXT_OFFSET_EM`]). It is the text swept from its own place to the offset (see
//! [`sweep_steps`]), drawn black beneath it.

/// The largest step, in framebuffer pixels, between two copies of an element that sweep its
/// shadow: a cost bound, not a measured value. A feature of the element narrower than the step
/// leaves a gap of the step minus its width between neighbouring copies; one at least as wide
/// leaves none. The strokes of text and art are assumed, not measured, to be at least 1 px wide at
/// the sizes the HUD is drawn at, so 2 px keeps the swept shape within 1 px of the exact one, with
/// 2 by 2 copies up to an offset of 2 px (the quad and art offset at 1920x1080). A step of 1 px
/// would be exact within 1 px for any feature but draws 3 by 3 copies at 2 px: about twice the
/// text preparing time (measured with about 170 glyphs: 0.22 against 0.47 ms per prepare).
pub const MAX_SWEEP_STEP_PX: f32 = 2.0;

/// The offsets from 0 to `reach` (framebuffer pixels), both ends included, in equal steps of at
/// most [`MAX_SWEEP_STEP_PX`]: copies of an element at every pair of them, one for each axis,
/// together sweep it from its place to the offset `(reach, reach)`. Only 0 for a `reach` of 0
/// or less, or one that is not finite.
pub fn sweep_steps(reach: f32) -> impl Iterator<Item = f32> + Clone {
    let reach = if reach.is_finite() {
        reach.max(0.0)
    } else {
        0.0
    };
    let steps = (reach / MAX_SWEEP_STEP_PX).ceil() as u32;
    (0..=steps).map(move |step| reach * step as f32 / steps.max(1) as f32)
}

/// Darkness of every shadow (rectangle, text and art), as a fraction of the alpha of its element
/// (which scales it, so a fading element fades its shadow) and of the HUD opacity.
///
/// Measured in the original (capture job `20261214-0057-hud_compass_strip`, 8 frames at 1920x1080,
/// and `20261213-1005-weapon`): 0.9994 (+0.0006, -0.0010), independent of the world behind it and
/// not weaker under dimmed icons, on the compass bar, end and letter ticks, letters, location
/// icons, quest marker, crosshair dot and ammo divider. The shadow is black with a hard edge.
/// A constant green of 2 to 3 bytes was seen in it and is not reproduced. The measurement was
/// taken at `fHUDOpacity` 1 with fully opaque elements: that a shadow fades with its element and
/// scales with the HUD opacity is unmeasured.
pub const ALPHA: f32 = 1.0;
/// The alpha each of `copies` overlapping copies of a shadow carries so that where all of them
/// overlap the shadow has `alpha`: `1 - (1 - alpha)^(1 / copies)`, the alpha at which `copies`
/// layers over one another add up to `alpha`; exactly 1 for an `alpha` of 1. Where only some of
/// the copies overlap, as along the edge of a swept shadow, the shadow is lighter than `alpha`. A
/// translucent shadow was not measured in the original, so this keeps the shadow of a fading
/// element from growing darker than the element's own alpha, not a measured look.
pub fn copy_alpha(alpha: f32, copies: usize) -> f32 {
    1.0 - (1.0 - alpha.clamp(0.0, 1.0)).powf(1.0 / copies.max(1) as f32)
}

/// Offset of a text shadow as a fraction of the font height. An earlier rule, not fitted to the
/// measurement of 2.0 +- 0.1 px on the compass letters at 1920x1080 (capture job
/// `20261217-1044-hud_compass_l`): it gives that for the letters' font, 19 stage pixels tall in
/// the game's `HUDMenu` (1.995 px at 1080p), so text follows this rule and quads and art the
/// fixed `QUAD_OFFSET_STAGE_PX` of the HUD, and the two are not unified without evidence of how
/// the original's text offset varies with the font height.
pub const TEXT_OFFSET_EM: f32 = 0.07;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_that_all_overlap_add_up_to_the_alpha_of_the_shadow() {
        let stacked = |copy: f32, copies: usize| 1.0 - (1.0 - copy).powi(copies as i32);
        for copies in [1_usize, 2, 4, 9] {
            assert_eq!(stacked(copy_alpha(1.0, copies), copies), 1.0, "{copies}");
            assert!(
                (stacked(copy_alpha(0.5, copies), copies) - 0.5).abs() < 1e-6,
                "{copies}"
            );
            assert_eq!(copy_alpha(0.0, copies), 0.0, "{copies}");
        }
    }

    #[test]
    fn the_sweep_steps_run_from_zero_to_the_reach_at_most_a_step_apart() {
        for reach in [0.5_f32, 1.0, 1.75, 2.0, 2.25, 3.0] {
            let steps: Vec<f32> = sweep_steps(reach).collect();
            assert_eq!(steps.first(), Some(&0.0), "{reach}");
            assert!(
                (steps.last().unwrap() - reach).abs() < 1e-6,
                "{reach}: {steps:?}"
            );
            for pair in steps.windows(2) {
                let step = pair[1] - pair[0];
                assert!(
                    step > 0.0 && step <= MAX_SWEEP_STEP_PX + 1e-6,
                    "{reach}: {steps:?}"
                );
            }
        }
        assert_eq!(sweep_steps(2.0).collect::<Vec<_>>(), [0.0, 2.0]);
        assert_eq!(sweep_steps(2.5).collect::<Vec<_>>(), [0.0, 1.25, 2.5]);
    }

    #[test]
    fn a_reach_of_nothing_sweeps_nowhere() {
        for reach in [0.0_f32, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(sweep_steps(reach).collect::<Vec<_>>(), [0.0], "{reach}");
        }
    }
}
