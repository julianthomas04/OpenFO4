//! The look of the shaded background a HUD component draws behind its content (declared in the
//! movie, see [`BackdropSpec`]): one flat translucent rectangle in the colour and alpha the
//! original was measured to produce.

use super::quad::{PxRect, QuadBuilder};
use crate::rendering::scaleform::shaded_background::BackdropSpec;
use crate::rendering::srgb::srgb_unit_to_linear;
use crate::rendering::ui_colour::UiTint;

/// What the backdrop looks like: not in the movie, measured in the original.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BackdropLook {
    /// The colour the rectangle is blended in as a fraction of the HUD colour, both as shown on
    /// screen (display bytes).
    pub colour_factor: f32,
    pub alpha: f32,
}

impl BackdropSpec {
    /// One flat rectangle over `frame`: the look's factor times the HUD colour's bytes, decoded
    /// to linear light and not tinted again, so it reaches the screen as those display values;
    /// its alpha times `alpha`.
    pub(super) fn emit(
        qb: &mut QuadBuilder,
        frame: PxRect,
        look: BackdropLook,
        tint: &UiTint,
        alpha: f32,
    ) {
        let [r, g, b] = tint
            .srgb_bytes()
            .map(|byte| srgb_unit_to_linear(f32::from(byte) / 255.0 * look.colour_factor));
        qb.rect_flat(frame, [r, g, b, look.alpha * alpha]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::hud::quad::{UNTINTED, recorded_rects};

    #[test]
    fn the_rectangle_is_the_hud_colour_times_the_factor_with_the_alpha_scaled() {
        let frame = PxRect {
            x: 10.0,
            y: 20.0,
            w: 300.0,
            h: 40.0,
        };
        let look = BackdropLook {
            colour_factor: 0.5,
            alpha: 0.5,
        };
        let tint = UiTint {
            color: [20_u8, 255, 0].map(|byte| srgb_unit_to_linear(f32::from(byte) / 255.0)),
            opacity: 1.0,
        };
        let mut verts = Vec::new();
        let mut qb = QuadBuilder::new(&mut verts, 640.0, 360.0, 2.0, [0.0, 0.0, 0.0, 0.6]);
        BackdropSpec::emit(&mut qb, frame, look, &tint, 0.5);
        qb.finish();
        let rects = recorded_rects(&verts, (640.0, 360.0));
        assert_eq!(rects.len(), 1, "a backdrop casts no shadow");
        let (rect, colour) = rects[0];
        assert!((rect.x - 10.0).abs() < 1e-3 && (rect.h - 40.0).abs() < 1e-3);
        let expected = [10.0 / 255.0 / 12.92, srgb_unit_to_linear(0.5), 0.0, 0.25];
        for (actual, expected) in colour.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-5, "{colour:?}");
        }
        assert!(verts.iter().all(|vertex| vertex.tint_weight == UNTINTED));
    }
}
