//! The HUD art pipeline: textured quads from the coverage atlas of [`super::art`], drawn in the
//! HUD pass with the HUD's tint bind group and its blending on display values (see
//! [`super::pipeline`]), so art and rectangles meet the screen the same way.

use super::art::ArtVertex;
use super::atlas::{Atlas, Changes, Slot};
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

/// The GPU copy of an [`Atlas`], brought up to date only with what changed in it.
pub struct AtlasTexture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    /// The atlas revision the texels hold.
    revision: u64,
}

impl AtlasTexture {
    /// Brings `held` up to the atlas at `revision`: nothing while it holds that revision, the
    /// rasters written since its own while the atlas keeps its size and was not emptied, all
    /// texels otherwise, into a new texture when the size changed.
    pub fn sync(
        held: &mut Option<Self>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &HudArtPipeline,
        atlas: &Atlas,
        revision: u64,
    ) {
        if held
            .as_ref()
            .is_some_and(|texture| texture.revision == revision)
        {
            return;
        }
        let (width, height) = atlas.size();
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = match held {
            Some(texture) if texture.texture.size() == size => texture,
            _ => held.insert(Self::create(device, pipeline, size)),
        };
        let write = |slot: Slot| {
            let start = slot.y as usize * width as usize + slot.x as usize;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d {
                        x: slot.x,
                        y: slot.y,
                        z: 0,
                    },
                    ..texture.texture.as_image_copy()
                },
                &atlas.coverage()[start..],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width),
                    rows_per_image: Some(slot.h),
                },
                wgpu::Extent3d {
                    width: slot.w,
                    height: slot.h,
                    depth_or_array_layers: 1,
                },
            );
        };
        match atlas.changes_since(texture.revision) {
            Changes::All => write(Slot {
                x: 0,
                y: 0,
                w: width,
                h: height,
            }),
            Changes::Slots(slots) => slots.into_iter().copied().for_each(write),
        }
        texture.revision = revision;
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
            revision: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::UVec2;
    use wgpu::util::DeviceExt;

    use super::*;
    use crate::assets::pipboy_art::HUD_PLAYER_SET_CLIP_ID;
    use crate::rendering::hud::art::test_support as art_fixture;
    use crate::rendering::hud::art::{ArtBuilder, HudArt};
    use crate::rendering::hud::layout::Layout;
    use crate::rendering::hud::pipeline::test_support::{SURFACE, drawn_on_display_view};
    use crate::rendering::hud::pipeline::{HudColours, HudPipeline};
    use crate::rendering::hud::quad::PxRect;
    use crate::rendering::srgb::srgb_to_linear;
    use crate::rendering::ui_colour::UiTint;

    const HUD_BYTES: [u8; 3] = [18, 255, 21];

    /// A 4 x 1 atlas whose texels cover fully, half, not at all and fully.
    fn atlas() -> Atlas {
        Atlas::holding(4, 1, vec![255, 128, 0, 255])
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
        let atlas = atlas();
        AtlasTexture::sync(&mut texture, device, queue, &art, &atlas, atlas.revision());
        let texture = texture.expect("synced");
        let vertex = |x: f32, y: f32, u: f32, v: f32| ArtVertex {
            pos: [x, y],
            texel: [u, v],
            slot: [0.0, 0.0, 4.0, 1.0],
            alpha,
            colour_weight,
            shadow: 0.0,
            reach: 0.0,
        };
        let quad = [
            vertex(-1.0, 1.0, 0.0, 0.0),
            vertex(-1.0, -1.0, 0.0, 1.0),
            vertex(1.0, -1.0, 4.0, 1.0),
            vertex(-1.0, 1.0, 0.0, 0.0),
            vertex(1.0, -1.0, 4.0, 1.0),
            vertex(1.0, 1.0, 4.0, 0.0),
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
        let law = crate::rendering::hud::CompassMarkerLaws::without_records().location;
        let far = covered_at(law.brightness(0.0));
        assert_eq!(far[1], 112, "{far:?}");
        assert!(within_one(far, [8, 112, 9]), "{far:?}");
    }

    #[test]
    fn a_colour_weight_above_one_raises_the_channels_and_clips_at_the_byte_range() {
        if crate::rendering::gpu_test::test_device("hud_art").is_none() {
            return;
        }
        let law = crate::rendering::hud::CompassMarkerLaws::without_records().location;
        let at_3000 = covered_at(law.brightness(law.nearness(3_000.0, 10_000.0)));
        assert!(within_one(at_3000, [19, 255, 22]), "{at_3000:?}");
        let at_the_marker = covered_at(law.brightness(law.nearness(0.0, 10_000.0)));
        assert!(
            within_one(at_the_marker, [20, 255, 23]),
            "{at_the_marker:?}"
        );
    }

    /// The framebuffer of [`drawn_art`]: the HUD stage at one pixel per stage pixel.
    const ART_FB: (u32, u32) = (1280, 720);

    /// The bytes of an [`ART_FB`] target cleared to `background` after the test art's player-set
    /// clip, white over its whole bounds (20 x 10 stage pixels, 10 left, 10 right, 6 above and 4
    /// below its registration point), was drawn through [`ArtBuilder`] at the stage point `at`,
    /// `size` times its size, with a shadow of `shadow_offset` pixels.
    fn drawn_art(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        at: (f32, f32),
        size: f32,
        shadow_offset: f32,
        background: wgpu::Color,
    ) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let library = art_fixture::library(dir.path(), vec![], &[]);
        let mut art = HudArt::load(
            &library,
            [art_fixture::TWO_FRAME_TYPE],
            art_fixture::MARKER_HEIGHT,
        )
        .unwrap();
        art.prepare(1.0).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let layout = Layout::hud_stage(ART_FB);
        let mut verts = Vec::new();
        let whole = PxRect {
            x: 0.0,
            y: 0.0,
            w: ART_FB.0 as f32,
            h: ART_FB.1 as f32,
        };
        let mut builder = ArtBuilder::new(&mut art, &mut verts, &layout, ART_FB, shadow_offset);
        builder.frame(frame, at, size, 1.0, 1.0, whole).unwrap();
        builder.finish();
        let hud = HudPipeline::new(device, SURFACE, HudColours::Linear);
        let pipeline = HudArtPipeline::new(device, SURFACE, &hud.tint_layout);
        let tint = UiTint {
            color: HUD_BYTES.map(srgb_to_linear),
            opacity: 1.0,
        };
        let tint = hud.create_tint_bind_group(device, &tint);
        let mut texture = None;
        let (atlas, revision) = art.atlas().unwrap();
        AtlasTexture::sync(&mut texture, device, queue, &pipeline, atlas, revision);
        let texture = texture.expect("synced");
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud_art_test_vertices"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let count = verts.len() as u32;
        drawn_on_display_view(
            device,
            queue,
            UVec2::new(ART_FB.0, ART_FB.1),
            background,
            |pass| pipeline.draw(pass, &tint, &texture, vertices.slice(..), count),
        )
    }

    fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 3] {
        rgb(bytes, (y * ART_FB.0 + x) as usize)
    }

    /// The 90 % to 10 % width of the falling edge of `profile` (coverage, 0 to 1, one value a
    /// pixel, starting inside the art), measured as the comparison with the original measures
    /// it: between the points where the profile, linear between pixel centres, crosses 0.9 and
    /// 0.1.
    fn edge_width(profile: &[f32]) -> f32 {
        let crossing = |level: f32| {
            let below = profile
                .iter()
                .position(|&value| value < level)
                .expect("the profile falls past the level");
            let (before, after) = (profile[below - 1], profile[below]);
            (below - 1) as f32 + (before - level) / (before - after)
        };
        crossing(0.1) - crossing(0.9)
    }

    /// The widest 90 % to 10 % edge an anti-aliased edge drawn texel for pixel has by
    /// [`edge_width`]: 0.8 px when the edge lies on a pixel border, up to 1.6 px when it halves a
    /// pixel (1 + 0.8 - 0.2), plus 0.02 px for the coverage rounded to a byte. The original
    /// measured 0.8 to 1.6 px; a raster shifted or stretched by a linear filter spans 2.1 to 2.6.
    const SHARP_EDGE_PX: f32 = 1.62;

    #[test]
    fn the_art_s_edges_are_as_sharp_as_one_anti_aliased_pixel_at_every_size_and_place() {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device("hud_art") else {
            return;
        };
        let green = |bytes: &[u8], x: u32, y: u32| f32::from(pixel(bytes, x, y)[1]) / 255.0;
        for size in [1.0_f32, 1.25, 1.446] {
            for x in [640.0_f32, 640.5, 640.25] {
                let bytes = drawn_art(&device, &queue, (x, 360.0), size, 0.0, wgpu::Color::BLACK);
                let (centre, row) = (x as u32, 359);
                let reach = (10.0 * size) as u32 + 3;
                let right: Vec<f32> = (centre..centre + reach)
                    .map(|column| green(&bytes, column, row))
                    .collect();
                let left: Vec<f32> = (centre - reach..=centre)
                    .rev()
                    .map(|column| green(&bytes, column, row))
                    .collect();
                let below: Vec<f32> = (row..row + reach)
                    .map(|y| green(&bytes, centre, y))
                    .collect();
                for (side, profile) in [("right", right), ("left", left), ("bottom", below)] {
                    let width = edge_width(&profile);
                    assert!(
                        width <= SHARP_EDGE_PX,
                        "size {size} at {x}, {side} edge {width} px: {profile:?}"
                    );
                }
            }
        }
    }

    /// A bright ground, 204 in every display byte.
    const BRIGHT_GROUND: wgpu::Color = wgpu::Color {
        r: 0.8,
        g: 0.8,
        b: 0.8,
        a: 1.0,
    };
    const GROUND: u8 = 204;

    fn assert_red(bytes: &[u8], x: u32, y: u32, expected: f32) {
        let red = pixel(bytes, x, y)[0];
        assert!(
            (f32::from(red) - expected).abs() <= 2.0,
            "({x}, {y}): red {red}, expected {expected}"
        );
    }

    #[test]
    fn the_shadow_is_black_right_of_and_below_the_art_and_leaves_the_ground_left_of_and_above_it() {
        let Some((device, queue)) = crate::rendering::gpu_test::test_device("hud_art") else {
            return;
        };
        // The art covers 630.5 to 650.5 across and 354.5 to 364.5 down, so its edge pixels are
        // half covered; the shadow reaches 2 px beyond its right and bottom edges.
        let bytes = drawn_art(&device, &queue, (640.5, 360.5), 1.0, 2.0, BRIGHT_GROUND);
        let ground = f32::from(GROUND);
        let half_art = 0.5 * f32::from(HUD_BYTES[0]);
        for y in 351..=367 {
            for x in 627..=629 {
                assert_red(&bytes, x, y, ground);
            }
        }
        for y in 351..=353 {
            for x in 627..=652 {
                assert_red(&bytes, x, y, ground);
            }
        }
        for y in 355..=363 {
            assert_red(&bytes, 630, y, half_art + 0.5 * ground);
        }
        for x in 631..=649 {
            assert_red(&bytes, x, 354, half_art + 0.5 * ground);
        }
        for y in 355..=363 {
            assert_red(&bytes, 650, y, half_art);
            assert_eq!(pixel(&bytes, 651, y), [0, 0, 0], "{y}");
            assert_red(&bytes, 652, y, 0.5 * ground);
            assert_red(&bytes, 653, y, ground);
        }
        for x in 631..=649 {
            assert_red(&bytes, x, 364, half_art);
            assert_eq!(pixel(&bytes, x, 365), [0, 0, 0], "{x}");
            assert_red(&bytes, x, 366, 0.5 * ground);
            assert_red(&bytes, x, 367, ground);
        }
        // Flush with the art's own left column below it and its own top row right of it, which
        // the art half covers, so the shadow there is half black.
        assert_red(&bytes, 630, 365, 0.5 * ground);
        assert_red(&bytes, 651, 354, 0.5 * ground);
    }
}
