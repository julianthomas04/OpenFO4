//! The drop shadow of HUD elements. The game's HUD movie stores no shadow (it has no filters), so
//! these values are native-engine statics, taken from measurements of the original game.
//!
//! The shadow is not one copy of the element moved by the offset `d`: it is the element swept from
//! its own place to the offset, so a pixel is shadow when the element covers the pixel `(-dx, -dy)`
//! from it for any `0 <= dx, dy <= d`, drawn opaque black beneath the element. Measured at
//! 1920x1080 on the compass bar, end and letter ticks, the letters N, E, S and W and the location
//! icons (capture jobs `20261214-0057-hud_compass_strip` and `20261214-0603-hud_compass_b1080`):
//! black lies directly below every bottom edge and right of every right edge along their whole
//! length, flush with the element's left and top, and never above or left of it. A rectangle's
//! shadow is therefore the rectangle grown right and down by `d`; text and art, whose shape is
//! only known on the GPU, are swept by copies at [`sweep_steps`].
//!
//! The copies of a swept shadow overlap, so each carries only part of the shadow's alpha
//! ([`copy_alpha`]).
//!
//! The original draws the same hard, opaque black shadow (2 px at 1920x1080, 1 px at 1600x900)
//! under every HUD kind measured: the compass bar, ticks, letters and icons at 1920x1080 (runs
//! `20261214-0057` and `20261214-1431`); HP text and bar at 1920x1080 (run `20261214-0928`); AP
//! text and bar at 1600x900 and 1440x1080 (runs `20261213-2347` and `20261214-1657`); the
//! activation prompt at 1600x900 (runs `20261214-1215` and `20261215-0315`); unselected
//! quick-loot rows at 1600x900 (run `20261214-2051`). It draws none under dark text on a filled
//! bar (the selected quick-loot row, run `20261214-2051`, 3 frames), so a renderer for such text
//! must not draw one. HUD message text is not measured.

use super::field_text::Shadow;
use crate::rendering::ui_colour::UiTint;

/// Offset of the shadow of a quad and of art, in stage pixels (of the 1280x720 stage): 4/3, which
/// is 2.0 px at 1920x1080, where the stage scale is 1.5. Measured in the original at 1920x1080:
/// 2.0 +- 0.1 px for rectangles, text and icons (capture jobs `20261214-0057-hud_compass_strip` and
/// `20261214-0603-hud_compass_b1080`). At 1600x900 and 1440x1080 the original showed 0.9 to
/// 1.75 px depending on the element, and the rule across resolutions is not settled (more frames
/// are requested); the 1.67 px this gives at 1600x900 is only inside the 1.6 +- 0.2 px measured
/// there on the message brackets, not a rule fitted to those frames.
pub const QUAD_OFFSET_STAGE_PX: f32 = 4.0 / 3.0;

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

/// Colour of a quad's shadow: black at [`ALPHA`].
pub const QUAD_COLOUR: [f32; 4] = [0.0, 0.0, 0.0, ALPHA];
/// Offset of a text shadow as a fraction of the font height. An earlier rule, not fitted to the
/// measurement of 2.0 +- 0.1 px on the compass letters at 1920x1080 (capture job
/// `20261217-1044-hud_compass_l`): it gives that for the letters' font, 19 stage pixels tall in
/// the game's `HUDMenu` (1.995 px at 1080p), so text follows this rule and quads
/// and art the fixed [`QUAD_OFFSET_STAGE_PX`], and the two are not unified without evidence of
/// how the original's text offset varies with the font height.
pub const TEXT_OFFSET_EM: f32 = 0.07;

/// The shadow of a text `size` stage pixels tall, drawn at `scale` framebuffer pixels per stage
/// pixel.
pub fn text(size: f32, scale: f32, tint: &UiTint) -> Shadow {
    Shadow {
        offset: size * scale * TEXT_OFFSET_EM,
        colour: [0, 0, 0, tint.shadow_alpha(ALPHA)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::hud::quad::{HudVertex, PxRect, QuadBuilder};

    fn tint(opacity: f32) -> UiTint {
        UiTint {
            color: [1.0; 3],
            opacity,
        }
    }

    #[test]
    fn a_text_shadow_is_opaque_black_at_full_hud_opacity_and_fades_with_the_opacity() {
        assert_eq!(text(20.0, 1.5, &tint(1.0)).colour, [0, 0, 0, 255]);
        assert_eq!(text(20.0, 1.5, &tint(0.5)).colour, [0, 0, 0, 128]);
    }

    #[test]
    fn the_quad_offset_is_two_pixels_at_1080p_swept_in_two_steps_per_axis() {
        let layout = crate::rendering::hud::layout::Layout::hud_stage((1920, 1080));
        let offset = layout.s(QUAD_OFFSET_STAGE_PX);
        assert!((offset - 2.0).abs() < 1e-6, "{offset}");
        assert_eq!(sweep_steps(offset).count(), 2);
    }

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
    fn the_shadow_of_an_opaque_rectangle_is_opaque_black() {
        let mut verts: Vec<HudVertex> = Vec::new();
        let mut quads = QuadBuilder::new(&mut verts, 100.0, 100.0, 2.0, QUAD_COLOUR);
        let rect = PxRect {
            x: 10.0,
            y: 10.0,
            w: 5.0,
            h: 5.0,
        };
        quads.rect(rect, [0.3, 1.0, 0.4, 1.0]);
        quads.finish();
        assert_eq!(verts[0].color, [0.0, 0.0, 0.0, 1.0]);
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
