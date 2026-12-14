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
//! The offset rules below are the earlier ones. The measured offset at 1920x1080 is 2.0 px; at
//! 1600x900 and 1440x1080 it is 0.9 to 1.75 px depending on the element and the axis, and no rule
//! has been found that fits every element there yet.

use super::field_text::Shadow;
use crate::rendering::ui_colour::UiTint;

/// Offset of a quad's shadow, in stage pixels.
pub const QUAD_OFFSET_STAGE_PX: f32 = 1.5;

/// The largest step, in framebuffer pixels, between two copies of an element that sweep its
/// shadow: a cost bound, not a measured value. A feature of the element narrower than the step
/// leaves a gap of the step minus its width between neighbouring copies; one at least as wide
/// leaves none. The strokes of text and art are assumed, not measured, to be at least 1 px wide at
/// the sizes the HUD is drawn at, so 2 px keeps the swept shape within 1 px of the exact one, with
/// 2 by 2 copies up to an offset of 2 px. A step of 1 px would be exact within 1 px for any
/// feature but draws 3 by 3 copies at 2 px: about twice the text preparing time (measured with
/// about 170 glyphs: 0.22 against 0.47 ms per prepare).
pub const MAX_SWEEP_STEP_PX: f32 = 2.0;

/// The offsets from 0 to `reach` (framebuffer pixels), both ends included, in equal steps of at
/// most [`MAX_SWEEP_STEP_PX`]: copies of an element at every pair of them, one for each axis,
/// together sweep it from its place to the offset `(reach, reach)`. Only 0 for a `reach` of 0
/// or less, or not a number.
pub fn sweep_steps(reach: f32) -> impl Iterator<Item = f32> + Clone {
    let reach = reach.max(0.0);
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
/// Colour of a quad's shadow: black at [`ALPHA`].
pub const QUAD_COLOUR: [f32; 4] = [0.0, 0.0, 0.0, ALPHA];
/// Offset of a text shadow as a fraction of the font height.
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
        for reach in [0.0_f32, -1.0, f32::NAN] {
            assert_eq!(sweep_steps(reach).collect::<Vec<_>>(), [0.0], "{reach}");
        }
    }
}
