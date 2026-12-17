//! The drop shadow of text, shared by the HUD and the menus drawn with egui: a native-engine
//! static that no movie stores, taken from measurements of the original game (see [`ALPHA`] and
//! [`TEXT_OFFSET_EM`]). It is the text swept from its own place to the offset (see
//! [`sweep_steps`]), drawn black beneath it.

use egui::{Color32, Painter};

use super::scaleform_text::{FieldStyle, PaintedField, paint_field};
use crate::ui_layout::scaleform_text::FieldGeometry;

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

/// Draws `text` in the field `geometry` over its drop shadow: black, down and right of the text
/// only, `TEXT_OFFSET_EM` of the font size away (in the painter's units), at [`ALPHA`] of the
/// text's own alpha. Measured on the button hint bar of the original at 1600x900, in the
/// container screen (job `20261214-2057-cl_xfer_click2`, frame `cl_open_2`) and in the Pip-Boy
/// (job `20261215-0045-quests_pipboy_quests`, frame `pq_list`): the pixel 2 px right of a solid
/// stroke has a median 0.38 (container) and 0.28 (Pip-Boy) of the shade's green and the one 2 px
/// below 0.81 and 0.46, and black reaches no pixel left of or above a stroke (median 1.0 at
/// 2 px), which 1.5 to 2 px of black swept right and down gives. The offset is the HUD text's, not fitted to these frames.
pub fn paint_shadowed(
    painter: &Painter,
    geometry: &FieldGeometry,
    text: &str,
    style: FieldStyle,
) -> PaintedField {
    let reach = geometry.size * TEXT_OFFSET_EM;
    let copies = sweep_steps(reach).count().pow(2);
    let alpha = copy_alpha(ALPHA * f32::from(style.colour.a()) / 255.0, copies);
    let shadow = FieldStyle {
        colour: Color32::from_black_alpha((alpha * 255.0).round() as u8),
        ..style
    };
    for down in sweep_steps(reach) {
        for across in sweep_steps(reach) {
            paint_field(painter, &geometry.translated(across, down), text, shadow);
        }
    }
    paint_field(painter, geometry, text, style)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::scaleform::fonts::{PipBoyFonts, Weight};
    use crate::ui_layout::scaleform_text::FontMetrics;
    use crate::ui_layout::values::Align;
    use egui::Pos2;

    const SIZE: f32 = 16.0;

    /// The text shapes `paint_shadowed` draws for "Shadow" in `colour`, in painted order, as the
    /// position and the colour of each.
    fn painted(colour: Color32) -> Vec<(Pos2, Color32)> {
        let ctx = egui::Context::default();
        let defaults = egui::FontDefinitions::default();
        let bytes = defaults.font_data["Ubuntu-Light"].font.to_vec();
        ctx.set_fonts(PipBoyFonts::new(bytes.clone(), bytes).definitions());
        let geometry = FieldGeometry::content_box(
            (0.0, 0.0),
            100.0,
            20.0,
            SIZE,
            Align::Left,
            FontMetrics {
                ascent: 0.9,
                descent: 0.2,
            },
        );
        let paint = |ctx: &egui::Context| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("shadow"),
                ));
                paint_shadowed(
                    &painter,
                    &geometry,
                    "Shadow",
                    FieldStyle::new(Weight::Regular, colour),
                );
            });
            output.textures_delta.clear();
            output
        };
        paint(&ctx);
        paint(&ctx)
            .shapes
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Text(text) => {
                    Some((text.pos, text.galley.job.sections[0].format.color))
                }
                _ => None,
            })
            .collect()
    }

    fn the_shadow_and_the_text(
        painted: &[(Pos2, Color32)],
    ) -> (&[(Pos2, Color32)], (Pos2, Color32)) {
        let (text, shadow) = painted.split_last().expect("the text is painted");
        (shadow, *text)
    }

    #[test]
    fn the_text_is_painted_last_over_black_copies_swept_right_and_down_by_the_em_fraction() {
        let tint = Color32::from_rgb(20, 250, 100);
        let painted = painted(tint);
        let (shadow, (text_at, text_colour)) = the_shadow_and_the_text(&painted);
        assert_eq!(text_colour, tint);
        let reach = SIZE * TEXT_OFFSET_EM;
        assert_eq!(shadow.len(), 4, "two steps on each axis: {shadow:?}");
        let mut offsets: Vec<(f32, f32)> = shadow
            .iter()
            .map(|(at, _)| (at.x - text_at.x, at.y - text_at.y))
            .collect();
        offsets.sort_by(|a, b| a.partial_cmp(b).unwrap());
        for (found, expected) in
            offsets
                .iter()
                .zip([(0.0, 0.0), (0.0, reach), (reach, 0.0), (reach, reach)])
        {
            assert!(
                (found.0 - expected.0).abs() < 1e-3 && (found.1 - expected.1).abs() < 1e-3,
                "{offsets:?}"
            );
        }
        assert!(shadow.iter().all(|(_, colour)| *colour == Color32::BLACK));
    }

    #[test]
    fn the_shadow_has_the_alpha_of_the_text_so_that_a_faded_text_fades_its_shadow() {
        let faded = Color32::from_rgba_unmultiplied(20, 250, 100, 128).gamma_multiply(1.0);
        let painted = painted(faded);
        let (shadow, _) = the_shadow_and_the_text(&painted);
        let copy = (copy_alpha(f32::from(faded.a()) / 255.0, 4) * 255.0).round() as u8;
        assert_eq!(shadow.len(), 4, "{shadow:?}");
        assert!(
            shadow.iter().all(|(_, colour)| colour.a() == copy),
            "{shadow:?}"
        );
        assert!(copy < 255 && copy > 0);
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
