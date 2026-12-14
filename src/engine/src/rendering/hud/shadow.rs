//! The drop shadow of HUD elements. The game's HUD movie stores no shadow (it has no filters), so
//! these values are native-engine statics, taken from measurements of the original game.

use super::field_text::Shadow;
use crate::rendering::ui_colour::UiTint;

/// Offset of a quad's shadow, in stage pixels.
pub const QUAD_OFFSET_STAGE_PX: f32 = 1.5;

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
}
