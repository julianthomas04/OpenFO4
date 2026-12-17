//! The dark panel behind the compass strip. The movie gives only its rectangle: the shape of
//! `CompassBGHolder_mc`, which is authored hidden and holds a flat bitmap without gradient, filter,
//! mask, colour transform or script. The original draws a panel over that rectangle natively: it
//! darkens the world towards a dim HUD colour, more strongly the lower the row, blending in display
//! bytes (the encoded values on screen) rather than in linear light, as the whole HUD does
//! ([`super::pipeline`]). Its look enters as [`MEASURED`].

use super::quad::{HudVertex, PxRect, UNTINTED};
use crate::rendering::srgb::srgb_unit_to_linear;
use crate::rendering::ui_colour::UiTint;

/// How much the panel's alpha grows per stage pixel down: 0.0254, 95 % interval 0.0249..0.0257.
/// Measured on 28 frames at 1920 x 1080 from capture jobs `20261214-0057-hud_compass_strip` (job A)
/// and `20261214-0603-hud_compass_b1080` (job B), day and night, by pairs of frames registered on
/// the same world point inside and outside the panel (cluster bootstrap over the frames), as the
/// slope of out = (1 - a) * world + a * colour in display bytes; the alpha is linear in the row and
/// the same in every channel. The earlier value 0.0228 came from job A alone, and a prediction made
/// with it and hashed before job B failed there. Not tested at other resolutions: the frames at
/// 1600 x 900 and 1440 x 1080 bound the alpha only to about 30 %.
const ALPHA_PER_STAGE_ROW: f32 = 0.0254;

/// Where the panel's alpha is zero, in stage pixels below the top of the clip's rectangle: the fit
/// of [`ALPHA_PER_STAGE_ROW`] puts it at stage y 637.6 against the clip top at 638, so -0.4. The
/// bootstrap interval is 637.4..637.8, but a per-band fit of the same frames puts it at
/// 637.05..637.36, so it is uncertain by about 0.5 stage pixels; slope and start are correlated
/// and both fits give the same alpha at the bottom of the panel. Same frames as there; the
/// earlier -1.1 came from job A alone and failed the same prediction.
const RAMP_START_BELOW_CLIP_TOP: f32 = -0.4;

/// The panel's colour as a fraction of the HUD colour in display bytes: 0.224, 95 % interval
/// 0.221..0.226, about (4, 57, 5) for the HUD colour (18, 255, 21). From the same fit and frames as
/// [`ALPHA_PER_STAGE_ROW`], with the hue held at the HUD colour's (the red and blue of a free fit
/// are dominated by the gain correction between frames). The earlier 0.231 came from job A alone
/// and failed the same prediction.
const COLOUR_FACTOR: f32 = 0.224;

/// What the panel looks like: not in the movie, measured in the original. The alpha is linear in
/// the stage row, zero `ramp_start` stage pixels below the top of the clip and growing by
/// `alpha_per_stage_row` per stage pixel down; the colour is `colour_factor` times the HUD colour,
/// both in display bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PanelLook {
    pub alpha_per_stage_row: f32,
    pub ramp_start: f32,
    pub colour_factor: f32,
}

pub(super) const MEASURED: PanelLook = PanelLook {
    alpha_per_stage_row: ALPHA_PER_STAGE_ROW,
    ramp_start: RAMP_START_BELOW_CLIP_TOP,
    colour_factor: COLOUR_FACTOR,
};

impl PanelLook {
    /// The alpha `depth` stage pixels below the top of the clip.
    fn alpha_at(self, depth: f32) -> f32 {
        self.alpha_per_stage_row * (depth - self.ramp_start)
    }

    /// The colour as linear light, as the HUD pipeline takes it: the factor times the HUD
    /// colour's bytes, decoded, so the pipeline encodes it back to those display values.
    fn colour(self, tint: &UiTint) -> [f32; 3] {
        tint.srgb_bytes()
            .map(|byte| srgb_unit_to_linear(f32::from(byte) / 255.0 * self.colour_factor))
    }
}

/// Replaces `verts` with the panel over `frame`, the framebuffer rectangle of a clip
/// `stage_height` stage pixels tall, on a target of `target` pixels. The colour reaches the shader
/// untinted; the alpha of the top and bottom edge is interpolated between them, which is the
/// measured linear ramp, and the HUD opacity still applies.
pub(super) fn emit(
    verts: &mut Vec<HudVertex>,
    frame: PxRect,
    stage_height: f32,
    look: PanelLook,
    tint: &UiTint,
    target: (u32, u32),
) {
    verts.clear();
    let [r, g, b] = look.colour(tint);
    let [left, top, right, bottom] = frame.clip_edges(target);
    let vertex = |x: f32, y: f32, alpha: f32| HudVertex {
        pos: [x, y],
        color: [r, g, b, alpha],
        tint_weight: UNTINTED,
    };
    let (top_alpha, bottom_alpha) = (look.alpha_at(0.0), look.alpha_at(stage_height));
    let top_left = vertex(left, top, top_alpha);
    let bottom_right = vertex(right, bottom, bottom_alpha);
    verts.extend_from_slice(&[
        top_left,
        vertex(left, bottom, bottom_alpha),
        bottom_right,
        top_left,
        bottom_right,
        vertex(right, top, top_alpha),
    ]);
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::rendering::hud::quad::recorded_rects;
    use crate::rendering::srgb::{linear_to_srgb_unit, srgb_to_linear};

    const HUD_BYTES: [u8; 3] = [18, 255, 21];
    const FB: (u32, u32) = (1920, 1080);

    pub(in crate::rendering::hud) fn hud_tint(opacity: f32) -> UiTint {
        UiTint {
            color: HUD_BYTES.map(srgb_to_linear),
            opacity,
        }
    }

    fn panel(stage_height: f32) -> Vec<HudVertex> {
        let frame = PxRect {
            x: 735.0,
            y: 957.0,
            w: 450.0,
            h: stage_height * 1.5,
        };
        let mut verts = vec![HudVertex {
            pos: [0.0; 2],
            color: [0.0; 4],
            tint_weight: 1.0,
        }];
        emit(
            &mut verts,
            frame,
            stage_height,
            MEASURED,
            &hud_tint(1.0),
            FB,
        );
        verts
    }

    fn assert_near(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-5, "{actual} vs {expected}");
    }

    #[test]
    fn the_panel_is_one_rectangle_over_its_frame() {
        let verts = panel(22.0);
        let rects = recorded_rects(&verts, (FB.0 as f32, FB.1 as f32));
        assert_eq!(rects.len(), 1);
        let (rect, _) = rects[0];
        for (actual, expected) in [rect.x, rect.y, rect.w, rect.h]
            .into_iter()
            .zip([735.0, 957.0, 450.0, 33.0])
        {
            assert!((actual - expected).abs() < 1e-3, "{rect:?}");
        }
    }

    #[test]
    fn the_alpha_ramps_from_the_top_to_the_bottom_edge_by_the_measured_slope_and_start() {
        let verts = panel(22.0);
        let top = MEASURED.alpha_per_stage_row * -MEASURED.ramp_start;
        let bottom = MEASURED.alpha_per_stage_row * (22.0 - MEASURED.ramp_start);
        for vertex in &verts {
            let is_top = vertex.pos[1] > verts[1].pos[1];
            assert_near(vertex.color[3], if is_top { top } else { bottom });
        }
        assert_near(top, ALPHA_PER_STAGE_ROW * -RAMP_START_BELOW_CLIP_TOP);
        assert_near(
            bottom,
            ALPHA_PER_STAGE_ROW * (22.0 - RAMP_START_BELOW_CLIP_TOP),
        );
    }

    #[test]
    fn the_colour_is_the_factor_times_the_hud_colour_in_display_values_untinted() {
        for vertex in panel(22.0) {
            let expected = HUD_BYTES.map(|byte| f32::from(byte) / 255.0 * COLOUR_FACTOR);
            for (linear, expected) in vertex.color.into_iter().zip(expected) {
                assert_near(linear_to_srgb_unit(linear), expected);
            }
            assert_eq!(vertex.tint_weight.to_bits(), UNTINTED.to_bits());
        }
    }

    /// The vanilla fit of `hud-compass_panel-blend-analysis.md` (28 frames at 1920 x 1080 of the
    /// capture jobs `20261214-0057-hud_compass_strip` and `20261214-0603-hud_compass_b1080`): the
    /// 95 % intervals of the alpha at stage y 650 and 656, with the clip top at stage y 638.
    #[test]
    fn the_alpha_lies_in_the_vanilla_intervals_at_stage_rows_650_and_656() {
        const CLIP_TOP_STAGE_Y: f32 = 638.0;
        for (stage_y, vanilla) in [(650.0, 0.312..=0.316), (656.0, 0.463..=0.469)] {
            let alpha = MEASURED.alpha_at(stage_y - CLIP_TOP_STAGE_Y);
            assert!(vanilla.contains(&alpha), "stage y {stage_y}: {alpha}");
        }
    }

    /// Same fit: the colour is 0.221..0.226 of the HUD colour in display bytes, about
    /// (4.0, 57.1, 4.7) for the HUD colour (18, 255, 21). The 0.01 byte slack covers f32 round-off
    /// through `linear_to_srgb_unit`.
    #[test]
    fn the_colour_lies_in_the_vanilla_interval_of_the_hud_colour_in_display_bytes() {
        const ENCODING_SLACK_BYTES: f32 = 0.01;
        let [r, g, b, _] = panel(22.0)[0].color;
        for (linear, hud) in [r, g, b].into_iter().zip(HUD_BYTES) {
            let display = linear_to_srgb_unit(linear) * 255.0;
            let hud = f32::from(hud);
            // R/B bounds follow from the factor at the HUD hue; a free R/B fit was unreliable (blend-analysis sec. 7).
            let vanilla = 0.221 * hud - ENCODING_SLACK_BYTES..=0.226 * hud + ENCODING_SLACK_BYTES;
            assert!(vanilla.contains(&display), "HUD byte {hud}: {display}");
        }
    }

    #[test]
    fn the_measured_alpha_stays_between_clear_and_opaque_over_the_clip() {
        for depth in [0.0, 22.0] {
            let alpha = MEASURED.alpha_at(depth);
            assert!((0.0..=1.0).contains(&alpha), "{depth}: {alpha}");
        }
    }

    /// A 4-pixel-wide strip of the panel at 1920 x 1080: 22 stage pixels are 33 rows.
    const STRIP: (u32, u32) = (4, 33);
    const STRIP_SCALE: f32 = 1.5;

    /// The bytes of a [`STRIP`] that held `world` in every channel after the panel is drawn over
    /// it the way the HUD draws it.
    fn drawn_over(device: &wgpu::Device, queue: &wgpu::Queue, world: u8) -> Vec<u8> {
        use crate::rendering::hud::pipeline::test_support::{SURFACE, drawn_on_display_view};
        use crate::rendering::hud::pipeline::{HudColours, HudPipeline};
        use wgpu::util::DeviceExt;
        let hud = HudPipeline::new(device, SURFACE, HudColours::Linear);
        let tint = hud.create_tint_bind_group(device, &hud_tint(1.0));
        let mut verts = Vec::new();
        let frame = PxRect {
            x: 0.0,
            y: 0.0,
            w: STRIP.0 as f32,
            h: STRIP.1 as f32,
        };
        emit(
            &mut verts,
            frame,
            STRIP.1 as f32 / STRIP_SCALE,
            MEASURED,
            &hud_tint(1.0),
            STRIP,
        );
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud_panel_test_vertices"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let level = f64::from(world) / 255.0;
        let background = wgpu::Color {
            r: level,
            g: level,
            b: level,
            a: 1.0,
        };
        let size = glam::UVec2::new(STRIP.0, STRIP.1);
        drawn_on_display_view(device, queue, size, background, |pass| {
            pass.set_pipeline(&hud.pipeline);
            pass.set_bind_group(0, &tint, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(0..verts.len() as u32, 0..1);
        })
    }

    /// out = (1 - a) * world + a * factor * HUD colour, all in display bytes, with the alpha of
    /// the stage row through the centre of framebuffer row `row`.
    fn display_byte_blend(world: u8, row: u32, channel: usize) -> f32 {
        let depth = (row as f32 + 0.5) / STRIP_SCALE;
        let alpha = MEASURED.alpha_per_stage_row * (depth - MEASURED.ramp_start);
        let colour = MEASURED.colour_factor * f32::from(HUD_BYTES[channel]);
        (1.0 - alpha) * f32::from(world) + alpha * colour
    }

    #[test]
    fn over_a_dark_and_a_bright_world_every_row_blends_in_display_bytes() {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device("hud_panel") else {
            return;
        };
        for world in [40_u8, 200] {
            let bytes = drawn_over(&device, &queue, world);
            for row in 0..STRIP.1 {
                for column in 0..STRIP.0 {
                    let texel = ((row * STRIP.0 + column) * 4) as usize;
                    for channel in 0..3 {
                        let actual = f32::from(bytes[texel + channel]);
                        let expected = display_byte_blend(world, row, channel);
                        assert!(
                            (actual - expected).abs() <= 1.0,
                            "world {world}, row {row}, channel {channel}: {actual} vs {expected}"
                        );
                    }
                }
            }
        }
    }
}
