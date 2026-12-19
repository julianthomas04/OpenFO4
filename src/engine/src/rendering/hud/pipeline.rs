//! The HUD render pipeline: a vertex-colored alpha-blended triangle pass with
//! NO depth attachment. Structurally a copy of `render_pipelines/debug_lines.rs`
//! adapted for triangles + a tint uniform. The absence of depth is load-bearing
//! (see the `depth_stencil: None` note below).
//!
//! # Where the HUD blends
//!
//! Everything the HUD pass draws (rectangles, the art of [`super::art_pipeline`] and the text)
//! goes into the surface's view without sRGB encoding ([`ui_gamma_format`]), so a translucent
//! element blends over the world as out = (1 - a) * world + a * colour on the display values,
//! not in linear light. Measured in the original on the compass panel: 28 frames at 1920x1080,
//! day and night; blending in linear light and in pure gamma 2.2 are refuted there. Not decided at
//! 1600x900 and 1440x1080. That the original blends the anti-aliased edges of text and art the
//! same way is assumed, not measured. An opaque pixel does not depend on where the blend happens:
//! its colour is still worked out in linear light and encoded once, so it keeps its bytes.

use wgpu::util::DeviceExt;

use super::quad::HudVertex;
use crate::rendering::post::tonemap::ui_gamma_format;
use crate::rendering::shaders;
use crate::rendering::ui_colour::UiTint;

/// What the colours handed to a [`HudPipeline`] are. Either way it draws into [`ui_gamma_format`];
/// the colours must reach it encoded exactly once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudColours {
    /// Vertex colours and tint in linear light, as the HUD keeps them: the shader multiplies them
    /// there and encodes the product.
    Linear,
    /// Display values, written as they are: the menus, which draw the movies' colours as authored.
    Display,
}

impl HudColours {
    fn fragment_entry(self) -> &'static str {
        match self {
            Self::Linear => "fs_from_linear",
            Self::Display => "fs_main",
        }
    }
}

pub struct HudPipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub tint_layout: wgpu::BindGroupLayout,
}

impl HudPipeline {
    /// The pipeline drawing into [`ui_gamma_format`] of `surface_format`, taking `colours`.
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        colours: HudColours,
    ) -> Self {
        let tint_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hud_tint_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline = Self::build(
            device,
            &tint_layout,
            ui_gamma_format(surface_format),
            colours,
        );
        Self {
            pipeline,
            tint_layout,
        }
    }

    fn build(
        device: &wgpu::Device,
        tint_layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        colours: HudColours,
    ) -> wgpu::RenderPipeline {
        let shader = shaders::HUD.compile(device);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("HUD Pipeline Layout"),
            bind_group_layouts: &[Some(tint_layout)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("HUD Pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(HudVertex::desc())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(colours.fragment_entry()),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            // No depth attachment. The HiZ occlusion pyramid is generated from
            // the depth buffer BEFORE this pass runs (rendering/mod.rs), so a
            // depth write here would stale next frame's culling. The HUD is
            // depth-agnostic; matches the egui pass (debug_ui.rs).
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        })
    }

    /// The bind group holding `tint`, the colour and opacity every HUD vertex is multiplied by.
    pub fn create_tint_bind_group(&self, device: &wgpu::Device, tint: &UiTint) -> wgpu::BindGroup {
        self.create_tint_uniform(device, tint).0
    }

    /// Like [`Self::create_tint_bind_group`], with the buffer the bind group reads, so the tint
    /// can be rewritten.
    pub fn create_tint_uniform(
        &self,
        device: &wgpu::Device,
        tint: &UiTint,
    ) -> (wgpu::BindGroup, wgpu::Buffer) {
        let tint_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud_tint"),
            contents: bytemuck::bytes_of(tint),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hud_tint_bg"),
            layout: &self.tint_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: tint_buffer.as_entire_binding(),
            }],
        });
        (bind_group, tint_buffer)
    }
}

/// Drawing HUD pipelines the way the HUD pass does, for the tests of this and sibling modules.
#[cfg(test)]
pub(in crate::rendering::hud) mod test_support {
    use glam::UVec2;

    /// The surface format the GPU tests draw into, through its view without sRGB encoding.
    pub const SURFACE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    /// The bytes of a `size` target of [`SURFACE`] cleared to `background` (display values) after
    /// `draw` drew into its view without sRGB encoding, as the HUD pass does.
    pub fn drawn_on_display_view(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: UVec2,
        background: wgpu::Color,
        draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) -> Vec<u8> {
        let display = super::ui_gamma_format(SURFACE);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hud_test_target"),
            size: crate::rendering::gpu_test::extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SURFACE,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[display],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(display),
            ..Default::default()
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hud_test_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(background),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            draw(&mut pass);
        }
        queue.submit(std::iter::once(encoder.finish()));
        crate::rendering::gpu_test::read_mip(device, queue, &target, 0, size, 4)
    }
}

#[cfg(test)]
mod tests {
    use glam::UVec2;
    use wgpu::util::DeviceExt;

    use super::test_support::{SURFACE, drawn_on_display_view};
    use super::*;
    use crate::rendering::gpu_test::{linear_to_srgb_byte, test_device};
    use crate::rendering::hud::quad::{PxRect, QuadBuilder};
    use crate::rendering::srgb::srgb_to_linear;

    const HUD_BYTES: [u8; 3] = [18, 255, 21];

    fn hud_tint() -> UiTint {
        UiTint {
            color: HUD_BYTES.map(srgb_to_linear),
            opacity: 1.0,
        }
    }

    fn pixel(x: u32) -> PxRect {
        PxRect {
            x: x as f32,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }
    }

    /// The bytes of a `width` x 1 target holding `world` in every channel after the rectangles
    /// `push` adds are drawn over it by the HUD pipeline under the HUD colour.
    fn drawn(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        world: u8,
        push: impl FnOnce(&mut QuadBuilder),
    ) -> Vec<u8> {
        let hud = HudPipeline::new(device, SURFACE, HudColours::Linear);
        let tint = hud.create_tint_bind_group(device, &hud_tint());
        let mut verts = Vec::new();
        let mut quads = QuadBuilder::new(&mut verts, width as f32, 1.0, 0.0, [0.0; 4]);
        push(&mut quads);
        quads.finish();
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud_pipeline_test_vertices"),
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
        drawn_on_display_view(device, queue, UVec2::new(width, 1), background, |pass| {
            pass.set_pipeline(&hud.pipeline);
            pass.set_bind_group(0, &tint, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(0..verts.len() as u32, 0..1);
        })
    }

    #[test]
    fn a_translucent_quad_blends_over_the_world_on_display_values_not_in_linear_light() {
        const ALPHA: f32 = 0.5;
        let Some((device, queue)) = test_device("hud_pipeline") else {
            return;
        };
        for world in [40_u8, 200] {
            let bytes = drawn(&device, &queue, 1, world, |quads| {
                quads.rect(pixel(0), [1.0, 1.0, 1.0, ALPHA]);
            });
            for (channel, &hud) in HUD_BYTES.iter().enumerate() {
                let actual = f32::from(bytes[channel]);
                let display = (1.0 - ALPHA) * f32::from(world) + ALPHA * f32::from(hud);
                assert!(
                    (actual - display).abs() <= 1.0,
                    "world {world}, channel {channel}: {actual} vs {display}"
                );
            }
            let linear = HUD_BYTES.map(|hud| {
                linear_to_srgb_byte(
                    (1.0 - ALPHA) * srgb_to_linear(world) + ALPHA * srgb_to_linear(hud),
                )
            });
            let apart = (0..3)
                .map(|channel| bytes[channel].abs_diff(linear[channel]))
                .max();
            assert!(
                apart > Some(10),
                "world {world}: {:?} is near the linear-light blend {linear:?}",
                &bytes[..3]
            );
        }
    }

    #[test]
    fn an_opaque_quad_shows_exactly_the_bytes_of_its_colour_at_every_level() {
        let Some((device, queue)) = test_device("hud_pipeline") else {
            return;
        };
        let bytes = drawn(&device, &queue, 257, 99, |quads| {
            quads.rect(pixel(256), [1.0, 1.0, 1.0, 1.0]);
            for level in 0..=255_u8 {
                let grey = srgb_to_linear(level);
                quads.rect_untinted(pixel(u32::from(level)), [grey, grey, grey, 1.0]);
            }
        });
        for level in 0..=255_u8 {
            let texel = usize::from(level) * 4;
            assert_eq!(bytes[texel..texel + 3], [level; 3], "level {level}");
        }
        assert_eq!(bytes[256 * 4..256 * 4 + 3], HUD_BYTES);
    }
}
