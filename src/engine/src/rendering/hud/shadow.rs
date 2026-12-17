//! The drop shadow of HUD elements. Its sweep steps, darkness and text offset rule are shared with
//! the menus drawn with egui (see [`crate::rendering::scaleform::shadow`]). The game's HUD movie
//! stores no shadow (it has no filters), so these values are native-engine statics, taken from measurements of the original game.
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
pub use crate::rendering::scaleform::shadow::{ALPHA, TEXT_OFFSET_EM, copy_alpha, sweep_steps};
use crate::rendering::ui_colour::UiTint;

/// Offset of the shadow of a quad and of art, in stage pixels (of the 1280x720 stage): 4/3, which
/// is 2.0 px at 1920x1080, where the stage scale is 1.5. Measured in the original at 1920x1080:
/// 2.0 +- 0.1 px for rectangles, text and icons (capture jobs `20261214-0057-hud_compass_strip` and
/// `20261214-0603-hud_compass_b1080`). At 1600x900 and 1440x1080 the original showed 0.9 to
/// 1.75 px depending on the element, and the rule across resolutions is not settled (more frames
/// are requested); the 1.67 px this gives at 1600x900 is only inside the 1.6 +- 0.2 px measured
/// there on the message brackets, not a rule fitted to those frames.
pub const QUAD_OFFSET_STAGE_PX: f32 = 4.0 / 3.0;

/// Colour of a quad's shadow: black at [`ALPHA`].
pub const QUAD_COLOUR: [f32; 4] = [0.0, 0.0, 0.0, ALPHA];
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
}
