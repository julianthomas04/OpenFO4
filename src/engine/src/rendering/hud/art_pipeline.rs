//! The HUD art pipeline: textured quads from the coverage atlas of [`super::art`], drawn in the
//! HUD pass with the HUD's tint bind group and its blending on display values (see
//! [`super::pipeline`]), so art and rectangles meet the screen the same way.

use super::art::ArtVertex;
use super::atlas::Atlas;
use crate::rendering::post::tonemap::ui_gamma_format;
use crate::rendering::shaders;

const ATLAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

pub struct HudArtPipeline {
    pipeline: wgpu::RenderPipeline,
    atlas_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl HudArtPipeline {
    /// The pipeline drawing into [`ui_gamma_format`] of `surface_format`. `tint_layout` is the HUD
    /// pipeline's: the art reads the same tint bind group.
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        tint_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let shader = shaders::HUD_ART.compile(device);
        let atlas_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hud_art_atlas_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("HUD Art Pipeline Layout"),
            bind_group_layouts: &[Some(tint_layout), Some(&atlas_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("HUD Art Pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(ArtVertex::desc())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: ui_gamma_format(surface_format),
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            // No depth, like the rest of the HUD pass (see `pipeline.rs`).
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hud_art_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            atlas_layout,
            sampler,
        }
    }

    /// Draws `vertex_count` vertices of `vertices` from `atlas` with the tint of `tint`.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        tint: &wgpu::BindGroup,
        atlas: &AtlasTexture,
        vertices: wgpu::BufferSlice<'_>,
        vertex_count: u32,
    ) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, tint, &[]);
        pass.set_bind_group(1, &atlas.bind_group, &[]);
        pass.set_vertex_buffer(0, vertices);
        pass.draw(0..vertex_count, 0..1);
    }
}

/// The GPU copy of an [`Atlas`], uploaded again only when a new atlas was built.
pub struct AtlasTexture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    generation: u64,
}

impl AtlasTexture {
    /// Brings `held` up to the atlas of `generation`: the texels are written when the generation
    /// differs, into the same texture while the size stays, into a new one otherwise.
    pub fn sync(
        held: &mut Option<Self>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &HudArtPipeline,
        atlas: &Atlas,
        generation: u64,
    ) {
        if held
            .as_ref()
            .is_some_and(|texture| texture.generation == generation)
        {
            return;
        }
        let (width, height) = atlas.packing.size;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        if held
            .as_ref()
            .is_none_or(|texture| texture.texture.size() != size)
        {
            *held = Some(Self::create(device, pipeline, size));
        }
        let Some(texture) = held.as_mut() else {
            return;
        };
        queue.write_texture(
            texture.texture.as_image_copy(),
            &atlas.coverage,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width),
                rows_per_image: Some(height),
            },
            size,
        );
        texture.generation = generation;
    }

    fn create(device: &wgpu::Device, pipeline: &HudArtPipeline, size: wgpu::Extent3d) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hud_art_atlas"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ATLAS_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hud_art_atlas_bg"),
            layout: &pipeline.atlas_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
                },
            ],
        });
        Self {
            texture,
            bind_group,
            generation: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::UVec2;
    use wgpu::util::DeviceExt;

    use super::*;
    use crate::rendering::hud::atlas::{Packing, Slot};
    use crate::rendering::hud::pipeline::test_support::{SURFACE, drawn_on_display_view};
    use crate::rendering::hud::pipeline::{HudColours, HudPipeline};
    use crate::rendering::srgb::srgb_to_linear;
    use crate::rendering::ui_colour::UiTint;

    const HUD_BYTES: [u8; 3] = [18, 255, 21];

    /// A 4 x 1 atlas whose texels cover fully, half, not at all and fully.
    fn atlas() -> Atlas {
        Atlas {
            scale: 1.0,
            packing: Packing {
                size: (4, 1),
                slots: vec![Slot {
                    x: 0,
                    y: 0,
                    w: 4,
                    h: 1,
                }],
            },
            coverage: vec![255, 128, 0, 255],
        }
    }

    /// What one draw of the whole atlas, texel for pixel, is made of.
    #[derive(Clone, Copy)]
    struct Draw {
        alpha: f32,
        /// The HUD opacity.
        opacity: f32,
        /// 1 for the HUD colour [`HUD_BYTES`], 0 for black.
        colour_weight: f32,
        background: wgpu::Color,
    }

    const OVER_BLACK: Draw = Draw {
        alpha: 1.0,
        opacity: 1.0,
        colour_weight: 1.0,
        background: wgpu::Color::BLACK,
    };

    /// The target's bytes after the atlas is drawn as `draw` says, the way the HUD pass draws it.
    fn drawn(device: &wgpu::Device, queue: &wgpu::Queue, draw: Draw) -> Vec<u8> {
        let Draw {
            alpha,
            opacity,
            colour_weight,
            background,
        } = draw;
        let hud = HudPipeline::new(device, SURFACE, HudColours::Linear);
        let art = HudArtPipeline::new(device, SURFACE, &hud.tint_layout);
        let tint = UiTint {
            color: HUD_BYTES.map(srgb_to_linear),
            opacity,
        };
        let tint = hud.create_tint_bind_group(device, &tint);
        let mut texture = None;
        AtlasTexture::sync(&mut texture, device, queue, &art, &atlas(), 1);
        let texture = texture.expect("synced");
        let vertex = |x: f32, y: f32, u: f32| ArtVertex {
            pos: [x, y],
            uv: [u, 0.5],
            alpha,
            colour_weight,
        };
        let quad = [
            vertex(-1.0, 1.0, 0.0),
            vertex(-1.0, -1.0, 0.0),
            vertex(1.0, -1.0, 1.0),
            vertex(-1.0, 1.0, 0.0),
            vertex(1.0, -1.0, 1.0),
            vertex(1.0, 1.0, 1.0),
        ];
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud_art_test_vertices"),
            contents: bytemuck::cast_slice(&quad),
            usage: wgpu::BufferUsages::VERTEX,
        });
        drawn_on_display_view(device, queue, UVec2::new(4, 1), background, |pass| {
            art.draw(pass, &tint, &texture, vertices.slice(..), 6);
        })
    }

    fn rgb(bytes: &[u8], texel: usize) -> [u8; 3] {
        [bytes[texel * 4], bytes[texel * 4 + 1], bytes[texel * 4 + 2]]
    }

    #[test]
    fn fully_covered_art_shows_the_configured_hud_bytes_and_uncovered_art_nothing() {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device("hud_art") else {
            return;
        };
        let bytes = drawn(&device, &queue, OVER_BLACK);
        assert_eq!(rgb(&bytes, 0), HUD_BYTES);
        assert_eq!(rgb(&bytes, 3), HUD_BYTES);
        assert_eq!(rgb(&bytes, 2), [0, 0, 0]);
    }

    /// The HUD colour blended over black with `weight` on display values.
    fn blended_over_black(weight: f32) -> [f32; 3] {
        HUD_BYTES.map(|byte| f32::from(byte) * weight)
    }

    fn near(actual: [u8; 3], expected: [f32; 3]) -> bool {
        actual
            .iter()
            .zip(expected)
            .all(|(&a, e)| (f32::from(a) - e).abs() <= 1.0)
    }

    #[test]
    fn partial_coverage_and_the_quads_alpha_blend_the_hud_colour_on_display_values() {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device("hud_art") else {
            return;
        };
        let expected = blended_over_black;
        let half_covered = rgb(&drawn(&device, &queue, OVER_BLACK), 1);
        assert!(
            near(half_covered, expected(128.0 / 255.0)),
            "{half_covered:?}"
        );
        let half_alpha = rgb(
            &drawn(
                &device,
                &queue,
                Draw {
                    alpha: 0.5,
                    ..OVER_BLACK
                },
            ),
            0,
        );
        assert!(near(half_alpha, expected(0.5)), "{half_alpha:?}");
    }

    #[test]
    fn the_hud_opacity_scales_the_alpha_of_fully_covered_art() {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device("hud_art") else {
            return;
        };
        let bytes = drawn(
            &device,
            &queue,
            Draw {
                opacity: 0.25,
                ..OVER_BLACK
            },
        );
        let covered = rgb(&bytes, 0);
        assert!(near(covered, blended_over_black(0.25)), "{covered:?}");
        let half_covered = rgb(&bytes, 1);
        let expected = blended_over_black(0.25 * 128.0 / 255.0);
        assert!(near(half_covered, expected), "{half_covered:?}");
    }

    const GREY_GROUND: wgpu::Color = wgpu::Color {
        r: 0.5,
        g: 0.5,
        b: 0.5,
        a: 1.0,
    };

    /// The bytes of the fully covered texel when the art is drawn at `colour_weight` over a grey
    /// ground.
    fn covered_at(colour_weight: f32) -> [u8; 3] {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device("hud_art") else {
            return HUD_BYTES;
        };
        let draw = Draw {
            colour_weight,
            background: GREY_GROUND,
            ..OVER_BLACK
        };
        rgb(&drawn(&device, &queue, draw), 0)
    }

    fn within_one(actual: [u8; 3], expected: [u8; 3]) -> bool {
        actual
            .iter()
            .zip(expected)
            .all(|(&a, e)| a.abs_diff(e) <= 1)
    }

    #[test]
    fn a_colour_weight_below_one_scales_the_display_bytes_whatever_lies_behind() {
        if crate::rendering::gpu_test::test_device("hud_art").is_none() {
            return;
        }
        let far = covered_at(crate::rendering::hud::compass_icons::FAR_FACTOR);
        assert_eq!(far[1], 112, "{far:?}");
        assert!(within_one(far, [8, 112, 9]), "{far:?}");
    }

    #[test]
    fn a_colour_weight_above_one_raises_the_channels_and_clips_at_the_byte_range() {
        if crate::rendering::gpu_test::test_device("hud_art").is_none() {
            return;
        }
        let law = crate::rendering::hud::compass_icons::LocationNearLaw::measured();
        let at_3000 = covered_at(law.brightness(law.nearness(3_000.0, 10_000.0)));
        assert!(within_one(at_3000, [19, 255, 22]), "{at_3000:?}");
        let at_the_marker = covered_at(law.brightness(law.nearness(0.0, 10_000.0)));
        assert!(
            within_one(at_the_marker, [20, 255, 23]),
            "{at_the_marker:?}"
        );
    }

    #[test]
    fn a_shadow_is_black_over_a_bright_background_wherever_it_is_fully_covered() {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device("hud_art") else {
            return;
        };
        let bytes = drawn(
            &device,
            &queue,
            Draw {
                colour_weight: 0.0,
                background: wgpu::Color::WHITE,
                ..OVER_BLACK
            },
        );
        assert_eq!(rgb(&bytes, 0), [0, 0, 0]);
        assert_eq!(rgb(&bytes, 3), [0, 0, 0]);
        assert_eq!(rgb(&bytes, 2), [255, 255, 255]);
    }
}
