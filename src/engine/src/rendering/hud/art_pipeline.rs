//! The HUD art pipeline: textured quads from the coverage atlas of [`super::art`], drawn in the
//! HUD pass with the HUD's tint bind group and its blending on display values (see
//! [`super::pipeline`]), so art and rectangles meet the screen the same way.

use super::art::ArtVertex;
use super::atlas::{Atlas, Slot};
use crate::rendering::post::tonemap::ui_gamma_format;
use crate::rendering::shaders;

const COVERAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

pub struct HudArtPipeline {
    pipeline: wgpu::RenderPipeline,
    atlas_layout: wgpu::BindGroupLayout,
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
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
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
        Self {
            pipeline,
            atlas_layout,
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

/// The GPU copy of an [`Atlas`]: its texture, brought up to date with the rasters added since the
/// last sync.
pub struct AtlasTexture {
    coverage: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    /// The atlas the textures copy.
    atlas: u64,
    /// How many of its rasters they hold.
    uploaded: usize,
}

impl AtlasTexture {
    /// Brings `held` up to `atlas`: the rasters added since it last synced while it copies the
    /// same atlas at the same size, all of them otherwise, into new textures when the size
    /// changed.
    pub fn sync(
        held: &mut Option<Self>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &HudArtPipeline,
        atlas: &Atlas,
    ) {
        let (width, height) = atlas.size();
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = match held {
            Some(texture) if texture.coverage.size() == size => texture,
            _ => held.insert(Self::create(device, pipeline, size)),
        };
        if texture.atlas != atlas.id() {
            texture.atlas = atlas.id();
            texture.uploaded = 0;
        }
        for &slot in &atlas.slots()[texture.uploaded..] {
            write_slot(queue, &texture.coverage, atlas.texels(), width, slot);
        }
        texture.uploaded = atlas.slots().len();
    }

    fn create(device: &wgpu::Device, pipeline: &HudArtPipeline, size: wgpu::Extent3d) -> Self {
        let coverage = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hud_art_coverage"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COVERAGE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let coverage_view = coverage.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hud_art_atlas_bg"),
            layout: &pipeline.atlas_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&coverage_view),
            }],
        });
        Self {
            coverage,
            bind_group,
            atlas: 0,
            uploaded: 0,
        }
    }
}

/// Copies the texels of `slot` from `texels`, an atlas `width` texels wide, into `texture`.
fn write_slot(queue: &wgpu::Queue, texture: &wgpu::Texture, texels: &[u8], width: u32, slot: Slot) {
    let start = slot.y as usize * width as usize + slot.x as usize;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d {
                x: slot.x,
                y: slot.y,
                z: 0,
            },
            ..texture.as_image_copy()
        },
        &texels[start..],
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
}

#[cfg(test)]
mod tests {
    use glam::UVec2;
    use resvg::usvg;
    use wgpu::util::DeviceExt;

    use super::*;
    use crate::rendering::gpu_test::test_device;
    use crate::rendering::hud::art::test_support as art_fixture;
    use crate::rendering::hud::art::{
        ArtBuilder, Discovery, HudArt, LargestSizes, MAX_SIZE_RATIO, RasterSpec,
    };
    use crate::rendering::hud::fine_raster::{self, FineRaster, Framing, OVERSAMPLE};
    use crate::rendering::hud::layout::Layout;
    use crate::rendering::hud::pipeline::test_support::{SURFACE, drawn_on_display_view};
    use crate::rendering::hud::pipeline::{HudColours, HudPipeline};
    use crate::rendering::hud::quad::PxRect;
    use crate::rendering::hud::shadow;
    use crate::rendering::hud::swept_reference;
    use crate::rendering::srgb::srgb_to_linear;
    use crate::rendering::ui_colour::UiTint;

    const HUD_BYTES: [u8; 3] = [18, 255, 21];

    /// The name the GPU tests of the art report a skip under.
    const GPU_TEST: &str = "hud_art";

    /// A 4 x 1 atlas whose texels cover fully, half, not at all and fully, with no shadow.
    fn atlas() -> Atlas {
        let mut atlas = Atlas::new(1, 4, 1, 4);
        atlas
            .insert(&FineRaster {
                width: 4,
                height: 1,
                coverage: vec![255, 128, 0, 255],
            })
            .unwrap();
        atlas
    }

    /// What one draw of the whole atlas, a texel a pixel, is made of.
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

    /// The HUD pipelines with the tint of [`HUD_BYTES`] at `opacity`.
    fn pipelines(device: &wgpu::Device, opacity: f32) -> (HudArtPipeline, wgpu::BindGroup) {
        let hud = HudPipeline::new(device, SURFACE, HudColours::Linear);
        let art = HudArtPipeline::new(device, SURFACE, &hud.tint_layout);
        let tint = UiTint {
            color: HUD_BYTES.map(srgb_to_linear),
            opacity,
        };
        let tint = hud.create_tint_bind_group(device, &tint);
        (art, tint)
    }

    /// The bytes of a `size` target cleared to `background` after `verts` were drawn from
    /// `atlas`, the way the HUD pass draws them.
    fn drawn_verts(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        atlas: &Atlas,
        verts: &[ArtVertex],
        opacity: f32,
        size: (u32, u32),
        background: wgpu::Color,
    ) -> Vec<u8> {
        let (pipeline, tint) = pipelines(device, opacity);
        let mut texture = None;
        AtlasTexture::sync(&mut texture, device, queue, &pipeline, atlas);
        let texture = texture.expect("synced");
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud_art_test_vertices"),
            contents: bytemuck::cast_slice(verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let count = verts.len() as u32;
        drawn_on_display_view(
            device,
            queue,
            UVec2::new(size.0, size.1),
            background,
            |pass| {
                if count > 0 {
                    pipeline.draw(pass, &tint, &texture, vertices.slice(..), count);
                }
            },
        )
    }

    /// The target's bytes after the atlas is drawn as `draw` says.
    fn drawn(device: &wgpu::Device, queue: &wgpu::Queue, draw: Draw) -> Vec<u8> {
        let vertex = |x: f32, y: f32, u: f32, v: f32| ArtVertex {
            pos: [x, y],
            texel: [u, v],
            slot: [0.0, 0.0, 4.0, 1.0],
            texels_per_px: 1.0,
            alpha: draw.alpha,
            colour_weight: draw.colour_weight,
            shadow: 0.0,
            swept_offset: [0.0; 2],
        };
        let quad = [
            vertex(-1.0, 1.0, 0.0, 0.0),
            vertex(-1.0, -1.0, 0.0, 1.0),
            vertex(1.0, -1.0, 4.0, 1.0),
            vertex(-1.0, 1.0, 0.0, 0.0),
            vertex(1.0, -1.0, 4.0, 1.0),
            vertex(1.0, 1.0, 4.0, 0.0),
        ];
        drawn_verts(
            device,
            queue,
            &atlas(),
            &quad,
            draw.opacity,
            (4, 1),
            draw.background,
        )
    }

    fn rgb(bytes: &[u8], texel: usize) -> [u8; 3] {
        [bytes[texel * 4], bytes[texel * 4 + 1], bytes[texel * 4 + 2]]
    }

    #[test]
    fn fully_covered_art_shows_the_configured_hud_bytes_and_uncovered_art_nothing() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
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
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let expected = blended_over_black;
        let half_covered = rgb(&drawn(&device, &queue, OVER_BLACK), 1);
        assert!(
            near(half_covered, expected(128.0 / 255.0)),
            "{half_covered:?}"
        );
        let half_alpha = Draw {
            alpha: 0.5,
            ..OVER_BLACK
        };
        let half_alpha = rgb(&drawn(&device, &queue, half_alpha), 0);
        assert!(near(half_alpha, expected(0.5)), "{half_alpha:?}");
    }

    #[test]
    fn the_hud_opacity_scales_the_alpha_of_fully_covered_art() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let quarter = Draw {
            opacity: 0.25,
            ..OVER_BLACK
        };
        let bytes = drawn(&device, &queue, quarter);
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
    fn covered_at(device: &wgpu::Device, queue: &wgpu::Queue, colour_weight: f32) -> [u8; 3] {
        let draw = Draw {
            colour_weight,
            background: GREY_GROUND,
            ..OVER_BLACK
        };
        rgb(&drawn(device, queue, draw), 0)
    }

    fn within_one(actual: [u8; 3], expected: [u8; 3]) -> bool {
        actual
            .iter()
            .zip(expected)
            .all(|(&a, e)| a.abs_diff(e) <= 1)
    }

    #[test]
    fn a_colour_weight_below_one_scales_the_display_bytes_whatever_lies_behind() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let law = crate::rendering::hud::CompassMarkerLaws::without_records().location;
        let far = covered_at(&device, &queue, law.brightness(0.0));
        assert_eq!(far[1], 112, "{far:?}");
        assert!(within_one(far, [8, 112, 9]), "{far:?}");
    }

    #[test]
    fn a_colour_weight_above_one_raises_the_channels_and_clips_at_the_byte_range() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let law = crate::rendering::hud::CompassMarkerLaws::without_records().location;
        let at_3000 = covered_at(
            &device,
            &queue,
            law.brightness(law.nearness(3_000.0, 10_000.0)),
        );
        assert!(within_one(at_3000, [19, 255, 22]), "{at_3000:?}");
        let at_the_marker =
            covered_at(&device, &queue, law.brightness(law.nearness(0.0, 10_000.0)));
        assert!(
            within_one(at_the_marker, [20, 255, 23]),
            "{at_the_marker:?}"
        );
    }

    /// The marker type of the probe clip, whose one frame a test writes.
    const PROBE_TYPE: u16 = 20;

    /// White mask art of the test bounds (20 x 10 symbol-local pixels, 10 left of, 10 right of,
    /// 6 above and 4 below the registration point) made of rectangles `[left, top, right,
    /// bottom]`, each with its opacity.
    fn rects_svg(rects: &[([f32; 4], f32)]) -> String {
        let shapes = rects
            .iter()
            .map(|&([left, top, right, bottom], opacity)| {
                format!(
                    r#"<rect x="{left}" y="{top}" width="{}" height="{}" fill="white" fill-opacity="{opacity}"/>"#,
                    right - left,
                    bottom - top
                )
            })
            .collect::<Vec<_>>()
            .concat();
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10" viewBox="-10 -6 20 10">{shapes}</svg>"#
        )
    }

    /// The whole test bounds.
    const BOUNDS: [f32; 4] = [-10.0, -6.0, 10.0, 4.0];

    /// How a probe draws its art.
    #[derive(Clone, Copy)]
    struct Probe {
        fb: (u32, u32),
        /// The registration point, in stage pixels.
        at: (f32, f32),
        size: f32,
        /// Whether the HUD's drop shadow is drawn.
        shadow: bool,
        /// The largest size the art is prepared for.
        largest: f32,
        clip: Option<PxRect>,
        background: wgpu::Color,
        /// The HUD opacity.
        opacity: f32,
    }

    impl Probe {
        fn at(fb: (u32, u32), at: (f32, f32)) -> Self {
            Self {
                fb,
                at,
                size: 1.0,
                shadow: true,
                largest: 1.0,
                clip: None,
                background: BRIGHT_GROUND,
                opacity: 1.0,
            }
        }

        fn layout(&self) -> Layout {
            Layout::hud_stage(self.fb)
        }

        fn reach(&self) -> f32 {
            if self.shadow {
                self.layout().s(shadow::QUAD_OFFSET_STAGE_PX)
            } else {
                0.0
            }
        }

        /// The framebuffer rectangle `[left, top, right, bottom]` the symbol-local `rect` is
        /// drawn at.
        fn on_screen(&self, [left, top, right, bottom]: [f32; 4]) -> [f32; 4] {
            let layout = self.layout();
            let (x, y) = layout.stage_point(self.at.0, self.at.1);
            let scale = layout.scale() * self.size;
            [
                x + left * scale,
                y + top * scale,
                x + right * scale,
                y + bottom * scale,
            ]
        }
    }

    /// The bytes of the probe's target after the probe clip, `svg`, was drawn as `probe` says.
    fn drawn_probe(device: &wgpu::Device, queue: &wgpu::Queue, svg: &str, probe: Probe) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let id = crate::assets::pipboy_art::hud_marker_clip_id(PROBE_TYPE);
        let library = art_fixture::library(
            dir.path(),
            vec![art_fixture::clip(&id, &["probe.svg"])],
            &[("probe.svg", svg.to_owned())],
        );
        let mut art = HudArt::load(&library, [PROBE_TYPE], art_fixture::MARKER_HEIGHT).unwrap();
        let layout = probe.layout();
        art.prepare(RasterSpec {
            scale: layout.scale(),
            shadow_offset: probe.reach(),
            largest: LargestSizes {
                markers: probe.largest,
                player_set: 1.0,
            },
        })
        .unwrap();
        let frame = art.marker(PROBE_TYPE, Discovery::Discovered).unwrap();
        let whole = PxRect {
            x: 0.0,
            y: 0.0,
            w: probe.fb.0 as f32,
            h: probe.fb.1 as f32,
        };
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(&mut art, &mut verts, &layout, probe.fb);
        builder
            .frame(
                frame,
                probe.at,
                probe.size,
                1.0,
                1.0,
                probe.clip.unwrap_or(whole),
            )
            .unwrap();
        builder.finish();
        let atlas = art.atlas().unwrap();
        drawn_verts(
            device,
            queue,
            atlas,
            &verts,
            probe.opacity,
            probe.fb,
            probe.background,
        )
    }

    /// A bright ground, 204 in every display byte.
    const BRIGHT_GROUND: wgpu::Color = wgpu::Color {
        r: 0.8,
        g: 0.8,
        b: 0.8,
        a: 1.0,
    };
    const GROUND: f32 = 204.0;

    /// The shares of the pixel `(x, y)` of a target `width` pixels wide over [`BRIGHT_GROUND`]
    /// that show the art and the world, from its red and green bytes; the rest shows black.
    fn shares(bytes: &[u8], width: u32, (x, y): (u32, u32)) -> (f32, f32) {
        let [red, green, _] = rgb(bytes, (y * width + x) as usize).map(f32::from);
        let [hud_red, hud_green, _] = HUD_BYTES.map(f32::from);
        let art = (green - red) / (hud_green - hud_red);
        (art, (red - art * hud_red) / GROUND)
    }

    /// The area of the rectangle `[left, top, right, bottom]` in the pixel `(x, y)`.
    fn area_in([left, top, right, bottom]: [f32; 4], (x, y): (u32, u32)) -> f32 {
        let (x, y) = (x as f32, y as f32);
        let across = (right.min(x + 1.0) - left.max(x)).max(0.0);
        let down = (bottom.min(y + 1.0) - top.max(y)).max(0.0);
        across * down
    }

    /// How far an edge of the art or its shadow may move a pixel's share, as a share of the
    /// pixel: the box filter takes a fine texel's coverage as spread over the texel, which puts
    /// up to a quarter of the texel an edge crosses on the wrong side of a pixel border, and the
    /// rasteriser resolves edges to a quarter texel, an eighth either way. Both are of texels at
    /// [`OVERSAMPLE`] a pixel, the fewest the art is drawn with.
    const EDGE_ERROR: f32 = (0.25 + 0.125) / OVERSAMPLE;
    /// What the bytes' rounding adds to every share.
    const BYTE_ERROR: f32 = 0.01;

    /// How many edges of `rect` (`[left, top, right, bottom]`) lie close enough to the pixel
    /// `(x, y)` to move its share: within the texel spread of the pixel, along the pixel's
    /// span.
    fn edges_near([left, top, right, bottom]: [f32; 4], (x, y): (u32, u32)) -> u32 {
        let reach = 0.25;
        let (x, y) = (x as f32, y as f32);
        let near = |edge: f32, start: f32| edge > start - reach && edge < start + 1.0 + reach;
        let along =
            |from: f32, to: f32, start: f32| to > start - reach && from < start + 1.0 + reach;
        let columns = [left, right]
            .into_iter()
            .filter(|&edge| near(edge, x) && along(top, bottom, y))
            .count();
        let rows = [top, bottom]
            .into_iter()
            .filter(|&edge| near(edge, y) && along(left, right, x))
            .count();
        (columns + rows) as u32
    }

    /// Checks every pixel around the art `rect` (symbol-local) of `opacity` drawn by `probe`:
    /// the art's share is its area times its opacity, the black share the area of the art swept
    /// by the reach times what the art leaves uncovered (the shadow lies under the art), and nothing
    /// outside the probe's clip; each within [`EDGE_ERROR`] for every edge of its region near the
    /// pixel. Nothing of the shadow lies beside the art's left and top edges.
    fn assert_drawn(bytes: &[u8], probe: Probe, rect: [f32; 4], opacity: f32) {
        let art = probe.on_screen(rect);
        let reach = probe.reach();
        let swept = [art[0], art[1], art[2] + reach, art[3] + reach];
        // The black region of opaque art: right of it and below it.
        let right_band = [art[2], art[1], swept[2], swept[3]];
        let bottom_band = [art[0], art[3], art[2], swept[3]];
        let (width, height) = probe.fb;
        let clamp = |value: f32, end: u32| value.clamp(0.0, end as f32) as u32;
        let xs = clamp(art[0].floor() - 2.0, width)..clamp(swept[2].ceil() + 2.0, width);
        let ys = clamp(art[1].floor() - 2.0, height)..clamp(swept[3].ceil() + 2.0, height);
        for y in ys {
            for x in xs.clone() {
                let pixel = (x, y);
                let inside = probe.clip.is_none_or(|clip| {
                    let (px, py) = (x as f32, y as f32);
                    px >= clip.x
                        && px + 1.0 <= clip.x + clip.w
                        && py >= clip.y
                        && py + 1.0 <= clip.y + clip.h
                });
                let (art_expected, swept_expected) = if inside {
                    (opacity * area_in(art, pixel), area_in(swept, pixel))
                } else {
                    (0.0, 0.0)
                };
                let black_expected = swept_expected * (1.0 - art_expected);
                let (art_share, world) = shares(bytes, width, pixel);
                let black = 1.0 - art_share - world;
                let art_edges = edges_near(art, pixel);
                let art_tolerance = BYTE_ERROR + EDGE_ERROR * art_edges as f32;
                assert!(
                    (art_share - art_expected).abs() <= art_tolerance,
                    "{pixel:?}: art {art_share} vs {art_expected} (art {art:?})"
                );
                let black_edges =
                    edges_near(right_band, pixel) + edges_near(bottom_band, pixel) + art_edges;
                let black_tolerance = BYTE_ERROR + EDGE_ERROR * black_edges as f32;
                assert!(
                    (black - black_expected).abs() <= black_tolerance,
                    "{pixel:?}: black {black} vs {black_expected} (swept {swept:?})"
                );
            }
        }
    }

    /// The layouts the shadow is checked at, with their reach: 1.667 px at 1600 x 900, 2 px at
    /// 1920 x 1080 and 2.667 px at 2560 x 1440.
    const FRAMEBUFFERS: [(u32, u32); 3] = [(1600, 900), (1920, 1080), (2560, 1440)];

    /// The stage point that puts the symbol-local point `local` of art drawn at `size` at the
    /// framebuffer point `target` of `fb`.
    fn placing(fb: (u32, u32), local: (f32, f32), size: f32, target: (f32, f32)) -> (f32, f32) {
        let scale = Layout::hud_stage(fb).scale();
        let (origin_x, origin_y) = Layout::hud_stage(fb).stage_point(0.0, 0.0);
        (
            (target.0 - origin_x) / scale - local.0 * size,
            (target.1 - origin_y) / scale - local.1 * size,
        )
    }

    #[test]
    fn thin_strokes_cast_a_black_shadow_out_to_their_edge_plus_the_reach_at_every_phase() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        for fb in FRAMEBUFFERS {
            for width in [0.5, 1.0] {
                for phase in [0.0, 0.25, 0.5] {
                    let upright = [-2.0, -5.0, -2.0 + width, 3.0];
                    let lying = [-8.0, -2.0, 6.0, -2.0 + width];
                    let base = (fb.0 as f32 / 2.0, fb.1 as f32 / 2.0);
                    for (rect, edge) in [
                        (upright, (base.0 + phase, base.1)),
                        (lying, (base.0, base.1 + phase)),
                    ] {
                        let at = placing(fb, (rect[0], rect[1]), 1.0, edge);
                        let probe = Probe::at(fb, at);
                        let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 1.0)]), probe);
                        assert_drawn(&bytes, probe, rect, 1.0);
                    }
                }
            }
        }
    }

    #[test]
    fn the_shadow_is_black_right_of_and_below_the_art_and_leaves_the_world_left_of_and_above_it() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let rect = [-6.0, -4.0, 5.0, 3.0];
        for fb in FRAMEBUFFERS {
            for (phase_x, phase_y) in [(0.0, 0.0), (0.5, 0.25), (0.25, 0.5), (0.125, 0.875)] {
                let corner = (fb.0 as f32 / 2.0 + phase_x, fb.1 as f32 / 2.0 + phase_y);
                for size in [1.0, 1.25, 1.446] {
                    let at = placing(fb, (rect[0], rect[1]), size, corner);
                    let probe = Probe {
                        size,
                        largest: 1.446,
                        ..Probe::at(fb, at)
                    };
                    let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 1.0)]), probe);
                    assert_drawn(&bytes, probe, rect, 1.0);
                }
            }
        }
    }

    /// The original draws the shadow plainly under the art: on the partly covered rim pixels of
    /// the art's left and top edges the world keeps a weight of 0.182 on average (n = 35, capture
    /// job `20261214-1431-hud_compass_d1080`, frames v9000 to v900), about `(1 - c)^2` for the
    /// coverage `c` of such a pixel, not the `1 - c` of art with no shadow beneath its rim (which
    /// let the rim overshoot the core colour: engine shot `strip_1002987` `p10000_h16`, pixel
    /// 966, 964, green 117 against the core's 112). Here the pixel the art's left edge halves.
    #[test]
    fn the_shadow_lies_under_the_arts_own_partly_covered_rim_pixels() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let fb = (1920, 1080);
        let rect = [-6.0, -4.0, 5.0, 3.0];
        let at = placing(fb, (rect[0], rect[1]), 1.0, (1000.5, 600.0));
        let probe = Probe::at(fb, at);
        let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 1.0)]), probe);
        let (art, world) = shares(&bytes, fb.0, (1000, 605));
        assert!((art - 0.5).abs() <= 2.0 * BYTE_ERROR, "art {art}");
        assert!(
            (world - 0.25).abs() <= 2.0 * BYTE_ERROR,
            "world {world} against 0.25 (0.5 without a shadow under the rim)"
        );
    }

    #[test]
    fn at_1920_by_1080_the_shadow_is_two_crisp_pixels_and_the_third_shows_the_world() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let fb = (1920, 1080);
        let rect = [-6.0, -4.0, 5.0, 3.0];
        let at = placing(fb, (rect[2], rect[3]), 1.0, (1000.0, 600.0));
        let probe = Probe::at(fb, at);
        let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 1.0)]), probe);
        for (pixel, world) in [((1000, 595), 0.0), ((1001, 595), 0.0), ((1002, 595), 1.0)] {
            let (_, measured) = shares(&bytes, fb.0, pixel);
            assert!(
                (measured - world).abs() <= 2.0 * BYTE_ERROR,
                "{pixel:?}: {measured}"
            );
        }
        for (pixel, world) in [((995, 600), 0.0), ((995, 601), 0.0), ((995, 602), 1.0)] {
            let (_, measured) = shares(&bytes, fb.0, pixel);
            assert!(
                (measured - world).abs() <= 2.0 * BYTE_ERROR,
                "{pixel:?}: {measured}"
            );
        }
    }

    #[test]
    fn semi_transparent_art_shows_its_shadow_through_it_and_beyond_it() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let rect = [-4.0, -3.0, 4.0, 2.0];
        for fb in [(1600, 900), (2560, 1440)] {
            let at = placing(fb, (rect[0], rect[1]), 1.0, (700.25, 400.5));
            let probe = Probe::at(fb, at);
            let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 0.5)]), probe);
            assert_drawn(&bytes, probe, rect, 0.5);
        }
    }

    /// Measured in the original game, job `20261217-1723-hud_compass_m2_100`: relative shadow
    /// strength 0.496 at HUD opacity 0.5, 0.241 at 0.25. The pre-registered pixel-count condition
    /// was met by one of four icon poses; the result is the same without the 1 px exclusion.
    #[test]
    fn the_shadow_fades_with_the_hud_opacity_as_in_the_original() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let rect = [-4.0, -3.0, 4.0, 2.0];
        let fb = (2560, 1440);
        for opacity in [0.5, 0.25] {
            let at = placing(fb, (rect[0], rect[1]), 1.0, (700.0, 400.0));
            let probe = Probe {
                opacity,
                ..Probe::at(fb, at)
            };
            let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 1.0)]), probe);
            let art = probe.on_screen(rect);
            let band = [art[2], art[1], art[2] + probe.reach(), art[3]];
            let pixel = (art[2].floor() as u32, f32::midpoint(art[1], art[3]) as u32);
            let (art_share, world) = shares(&bytes, fb.0, pixel);
            let black = 1.0 - art_share - world;
            let tolerance = BYTE_ERROR + EDGE_ERROR * edges_near(band, pixel) as f32;
            assert!(
                (black - opacity * area_in(band, pixel)).abs() <= tolerance,
                "opacity {opacity}: black {black} at {pixel:?}"
            );
        }
    }

    #[test]
    fn art_partly_off_the_top_left_of_the_framebuffer_is_drawn_where_it_is_on_it() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let fb = (1600, 900);
        let rect = [-6.0, -4.0, 5.0, 3.0];
        let at = placing(fb, (rect[0], rect[1]), 1.0, (-5.3, -3.6));
        let probe = Probe::at(fb, at);
        let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 1.0)]), probe);
        assert_drawn(&bytes, probe, rect, 1.0);
    }

    #[test]
    fn art_just_left_of_the_clip_draws_the_part_of_its_shadow_inside_the_clip() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let fb = (1920, 1080);
        let rect = [-6.0, -4.0, 5.0, 3.0];
        let at = placing(fb, (rect[2], rect[1]), 1.0, (900.5, 500.0));
        let clip = PxRect {
            x: 901.0,
            y: 0.0,
            w: 500.0,
            h: 1080.0,
        };
        let probe = Probe {
            clip: Some(clip),
            ..Probe::at(fb, at)
        };
        let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 1.0)]), probe);
        let (_, world) = shares(&bytes, fb.0, (901, 505));
        assert!(
            world <= 2.0 * BYTE_ERROR,
            "the shadow inside the clip: world {world}"
        );
        assert_drawn(&bytes, probe, rect, 1.0);
    }

    #[test]
    fn at_the_smallest_size_a_frame_is_prepared_for_its_edges_and_full_shadow_are_drawn() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let rect = [-6.0, -4.0, 5.0, 3.0];
        // A footprint of 12 to 15 texels a pixel, at places its texels do not line up with.
        for largest in [3.0, 3.7, MAX_SIZE_RATIO] {
            for fb in FRAMEBUFFERS {
                for (phase_x, phase_y) in [(0.3, 0.1), (0.7, 0.45)] {
                    let corner = (fb.0 as f32 / 2.0 + phase_x, fb.1 as f32 / 2.0 + phase_y);
                    let at = placing(fb, (rect[0], rect[1]), 1.0, corner);
                    let probe = Probe {
                        largest,
                        ..Probe::at(fb, at)
                    };
                    let bytes = drawn_probe(&device, &queue, &rects_svg(&[(rect, 1.0)]), probe);
                    assert_drawn(&bytes, probe, rect, 1.0);
                }
            }
        }
    }

    /// The area of the convex hull of `points`.
    fn hull_area(points: &[(f32, f32)]) -> f32 {
        let mut sorted = points.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let cross = |o: (f32, f32), a: (f32, f32), b: (f32, f32)| {
            (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
        };
        let half = |points: &mut dyn Iterator<Item = &(f32, f32)>| {
            let mut chain: Vec<(f32, f32)> = Vec::new();
            for &point in points {
                while chain.len() >= 2
                    && cross(chain[chain.len() - 2], chain[chain.len() - 1], point) <= 0.0
                {
                    chain.pop();
                }
                chain.push(point);
            }
            chain.pop();
            chain
        };
        let mut hull = half(&mut sorted.iter());
        hull.extend(half(&mut sorted.iter().rev()));
        let doubled: f32 = (0..hull.len())
            .map(|at| {
                let (a, b) = (hull[at], hull[(at + 1) % hull.len()]);
                a.0 * b.1 - b.0 * a.1
            })
            .sum();
        doubled.abs() / 2.0
    }

    #[test]
    fn a_thin_diagonal_stroke_at_the_smallest_size_covers_with_its_shadow_the_area_of_the_stroke_swept_by_the_reach()
     {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        // A stroke of 0.5 symbol-local pixels at 45 degrees from (-5, -4) to (3, 4).
        let (from, to, width) = ((-5.0_f32, -4.0_f32), (3.0_f32, 4.0_f32), 0.5_f32);
        let svg = shapes_svg(&format!(
            r#"<path d="M{} {} L{} {}" stroke="white" stroke-width="{width}" fill="none"/>"#,
            from.0, from.1, to.0, to.1
        ));
        let side = width / 2.0 / 2.0_f32.sqrt();
        for largest in [3.0, 3.7, MAX_SIZE_RATIO] {
            for fb in [(1600, 900), (2560, 1440)] {
                let probe = Probe {
                    largest,
                    ..Probe::at(fb, placing(fb, (0.0, 0.0), 1.0, (800.3, 450.6)))
                };
                let scale = probe.layout().scale();
                // Whole fine texels, at `OVERSAMPLE` times the largest-to-drawn size ratio a pixel.
                let per_px = OVERSAMPLE * largest;
                let reach = (probe.reach() * per_px).round() / per_px;
                let corners = [
                    (from.0 - side, from.1 + side),
                    (from.0 + side, from.1 - side),
                    (to.0 - side, to.1 + side),
                    (to.0 + side, to.1 - side),
                ];
                let swept: Vec<(f32, f32)> = corners
                    .iter()
                    .flat_map(|&(x, y)| {
                        [(0.0, 0.0), (reach, 0.0), (0.0, reach), (reach, reach)]
                            .map(|(dx, dy)| (x * scale + dx, y * scale + dy))
                    })
                    .collect();
                let expected = hull_area(&swept);
                let bytes = drawn_probe(&device, &queue, &svg, probe);
                let covered: f32 = (0..fb.0 * fb.1)
                    .map(|index| 1.0 - shares(&bytes, fb.0, (index % fb.0, index / fb.0)).1)
                    .sum();
                println!("{fb:?} {largest}: covered {covered} expected {expected}");
                assert!(
                    (covered - expected).abs() <= STROKE_AREA_ERROR * expected,
                    "{fb:?} at ratio {largest}: covered {covered} px against {expected}"
                );
            }
        }
    }

    /// Art of the test bounds that is not made of rectangles: the shapes the shadow's fields
    /// are tested on, each of which has edges the shadow's sources lie along in texels that are
    /// partly covered, with a full source farther along the row and the column.
    const SWEPT_SHAPES: [(&str, &str); 4] = [
        ("a disc", r#"<circle cx="0" cy="-1" r="3" fill="white"/>"#),
        (
            "a diagonal stroke",
            r#"<path d="M-6 -4 L5 3" stroke="white" stroke-width="1.2" fill="none"/>"#,
        ),
        (
            "two strokes with a gap narrower than the reach",
            r#"<path d="M-3 -4 L-2 3 M-1.2 -4 L-0.2 3" stroke="white" stroke-width="1" fill="none"/>"#,
        ),
        (
            "concave art",
            r#"<path d="M4 -4 A4 4 0 1 0 4 2" stroke="white" stroke-width="1.2" fill="none"/>"#,
        ),
    ];

    fn shapes_svg(shapes: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10" viewBox="-10 -6 20 10">{shapes}</svg>"#
        )
    }

    /// How far the area the art and its shadow cover may differ from the area of the stroke
    /// swept by the reach, as a share of it.
    const STROKE_AREA_ERROR: f32 = 0.01;

    /// The black share of each pixel of the `columns` x `rows` pixels from the pixel `first` of
    /// the framebuffer, that the art `svg` drawn by `probe` leaves of its shadow, by the
    /// reference: the union of the art's fine coverage shifted by every offset in `0..=sweep`
    /// texels on both axes, averaged over the pixel, times what the art's coverage leaves. The
    /// art's bounds start on a pixel border, so its fine texels (four a pixel, the first after one
    /// of lead) line up with the pixels.
    fn reference_black(
        svg: &str,
        probe: Probe,
        sweep: f32,
        first: (u32, u32),
        (columns, rows): (usize, usize),
    ) -> Vec<f32> {
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
        let framing = Framing {
            density: OVERSAMPLE * probe.layout().scale() * probe.size,
            lead: 1,
            trail: 60,
        };
        let raster = fine_raster::rasterise(&tree, BOUNDS, framing).unwrap();
        let size = (raster.width as usize, raster.height as usize);
        let own: Vec<f32> = raster
            .coverage
            .iter()
            .map(|&byte| f32::from(byte) / 255.0)
            .collect();
        let swept = swept_reference::union_of_fine_coverage(&raster, sweep);
        let per_px = OVERSAMPLE as usize;
        let (_, _, own) = swept_reference::pixel_means(&own, size, 1, per_px);
        let (width, _, swept) = swept_reference::pixel_means(&swept, size, 1, per_px);
        let (left, top) = (first.0 as usize, first.1 as usize);
        (top..top + rows)
            .flat_map(|y| (left..left + columns).map(move |x| y * width + x))
            .map(|at| swept[at] * (1.0 - own[at]))
            .collect()
    }

    /// The reach in fine texels of `probe`'s shadow, at the four texels a pixel it is drawn at.
    fn reach_in_texels(probe: Probe) -> f32 {
        probe.reach() * OVERSAMPLE
    }

    /// How far a pixel's black share may differ from the union of the art's fine coverage swept
    /// by the reach rounded to whole texels, which the shadow is made from: the bytes the
    /// coverage and the target are stored in.
    const ROUNDED_REACH_ERROR: f32 = BYTE_ERROR;

    /// How far it may differ from the union swept by the reach itself: the reach is rounded to
    /// whole texels, a third of a texel at most at the reaches tested (6.667, 8 and 10.667
    /// texels), 1/12 px at four texels a pixel, on both axes. That moves the far edge of the
    /// shadow by 1/12 px on each axis, along its normal by at most 1/12 px times the sum of the
    /// normal's components, and the pixel's share by that times the length of the edge in the
    /// pixel, which is at most the reciprocal of the larger component: 2/12 of the pixel.
    const SWEPT_ERROR: f32 = BYTE_ERROR + 2.0 / 12.0;

    #[test]
    fn the_shadow_of_curved_and_sloped_art_is_the_union_of_the_art_shifted_over_the_reach() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        for fb in FRAMEBUFFERS {
            for (name, shapes) in SWEPT_SHAPES {
                let svg = shapes_svg(shapes);
                let corner = (fb.0 / 2 - 20, fb.1 / 2 - 12);
                let at = placing(
                    fb,
                    (BOUNDS[0], BOUNDS[1]),
                    1.0,
                    (corner.0 as f32, corner.1 as f32),
                );
                let probe = Probe::at(fb, at);
                let bytes = drawn_probe(&device, &queue, &svg, probe);
                let reach = reach_in_texels(probe);
                let scale = probe.layout().scale();
                let spare = probe.reach().ceil() as u32 + 3;
                let grid = (
                    (20.0 * scale).ceil() as u32 + spare,
                    (10.0 * scale).ceil() as u32 + spare,
                );
                for (sweep, limit, what) in [
                    (reach.round(), ROUNDED_REACH_ERROR, "rounded reach"),
                    (reach, SWEPT_ERROR, "reach"),
                ] {
                    let reference = reference_black(
                        &svg,
                        probe,
                        sweep,
                        (0, 0),
                        (grid.0 as usize, grid.1 as usize),
                    );
                    let mut worst = (0.0_f32, (0, 0));
                    for (index, expected) in reference.into_iter().enumerate() {
                        let pixel = (
                            corner.0 + (index % grid.0 as usize) as u32,
                            corner.1 + (index / grid.0 as usize) as u32,
                        );
                        let (art, world) = shares(&bytes, fb.0, pixel);
                        let error = (1.0 - art - world - expected).abs();
                        if error > worst.0 {
                            worst = (error, pixel);
                        }
                    }
                    assert!(
                        worst.0 <= limit,
                        "{fb:?} {name} against the union by the {what}: worst {worst:?}"
                    );
                }
            }
        }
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

    /// The widest 90 % to 10 % edge an anti-aliased edge has by [`edge_width`]: 0.8 px when the
    /// edge lies on a pixel border, up to 1.6 px when it halves a pixel (1 + 0.8 - 0.2), plus
    /// 0.02 px for the coverage rounded to a byte. The original measured 0.8 to 1.6 px; a raster
    /// shifted or stretched by a linear filter spans 2.1 to 2.6.
    const SHARP_EDGE_PX: f32 = 1.62;

    #[test]
    fn the_art_s_edges_are_as_sharp_as_one_anti_aliased_pixel_at_every_size_and_place() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let svg = rects_svg(&[(BOUNDS, 1.0)]);
        for fb in [(1280, 720), (1600, 900), (2560, 1440)] {
            for size in [1.0_f32, 1.25, 1.446] {
                for phase in [0.0_f32, 0.5, 0.25, 0.875] {
                    let centre = (fb.0 as f32 / 2.0 + phase, fb.1 as f32 / 2.0 + phase / 2.0);
                    let at = placing(fb, (0.0, 0.0), size, centre);
                    let probe = Probe {
                        size,
                        shadow: false,
                        largest: 1.446,
                        background: wgpu::Color::BLACK,
                        ..Probe::at(fb, at)
                    };
                    let bytes = drawn_probe(&device, &queue, &svg, probe);
                    let green =
                        |x: u32, y: u32| f32::from(rgb(&bytes, (y * fb.0 + x) as usize)[1]) / 255.0;
                    let (x, y) = (centre.0 as u32, centre.1 as u32);
                    let span = (15.0 * size * Layout::hud_stage(fb).scale()) as u32 + 3;
                    let right: Vec<f32> = (x..x + span).map(|column| green(column, y)).collect();
                    let left: Vec<f32> = (x - span..=x)
                        .rev()
                        .map(|column| green(column, y))
                        .collect();
                    let below: Vec<f32> = (y..y + span).map(|row| green(x, row)).collect();
                    let above: Vec<f32> = (y - span..=y).rev().map(|row| green(x, row)).collect();
                    for (side, profile) in [
                        ("right", right),
                        ("left", left),
                        ("bottom", below),
                        ("top", above),
                    ] {
                        let width = edge_width(&profile);
                        assert!(
                            width <= SHARP_EDGE_PX,
                            "{fb:?} size {size} phase {phase}, {side} edge {width} px: {profile:?}"
                        );
                    }
                }
            }
        }
    }

    /// Where the art ends on each side along the pixel column `x` of a probe's target, in
    /// framebuffer pixels: the first pixel the art covers less the share it leaves empty, and
    /// the last plus the share it covers.
    fn ink_ends(bytes: &[u8], fb: (u32, u32), x: u32) -> (f32, f32) {
        let art = |y: u32| shares(bytes, fb.0, (x, y)).0;
        let covered: Vec<u32> = (0..fb.1).filter(|&y| art(y) > 0.01).collect();
        let (first, last) = (covered[0], covered[covered.len() - 1]);
        (first as f32 + 1.0 - art(first), last as f32 + art(last))
    }

    /// The bottom line of the location icons as measured in the original at 1920x1080, in stage
    /// pixels: 985.5 to 985.7 framebuffer pixels.
    const ICON_LINE: f32 = 657.03;
    /// The sizes the bottom line is checked at, from the far size to the largest near one.
    const NEAR_SIZES: [f32; 5] = [1.0, 1.1, 1.2345, 1.37, 1.446];
    /// How far below the registration point the probe art of the whole bounds ends.
    const BOUNDS_BOTTOM: f32 = 4.0;

    #[test]
    fn a_location_icon_keeps_its_art_bottom_on_the_line_and_its_size_at_every_near_size() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let fb = (1920, 1080);
        let svg = rects_svg(&[(BOUNDS, 1.0)]);
        let line = ICON_LINE * 1.5;
        for size in NEAR_SIZES {
            let at = (640.37, ICON_LINE - size * BOUNDS_BOTTOM);
            let probe = Probe {
                size,
                shadow: false,
                largest: 1.446,
                ..Probe::at(fb, at)
            };
            let bytes = drawn_probe(&device, &queue, &svg, probe);
            let (top, bottom) = ink_ends(&bytes, fb, 960);
            assert!(
                (bottom - line).abs() <= 0.15,
                "{size}: bottom {bottom} vs {line}"
            );
            let height = 10.0 * size * 1.5;
            assert!(
                (bottom - top - height).abs() < 0.25,
                "{size}: {} vs {height}",
                bottom - top
            );
        }
    }

    #[test]
    fn the_player_set_marker_keeps_its_foot_on_the_bar_bottom_at_every_size() {
        let Some((device, queue)) = test_device(GPU_TEST) else {
            return;
        };
        let fb = (1920, 1080);
        let svg = rects_svg(&[(BOUNDS, 1.0)]);
        let foot = 664.37;
        for size in [1.0, 0.9, 0.8, 0.7, 2.0 / 3.0] {
            let probe = Probe {
                size,
                shadow: false,
                ..Probe::at(fb, (640.0, foot))
            };
            let bytes = drawn_probe(&device, &queue, &svg, probe);
            let (top, bottom) = ink_ends(&bytes, fb, 960);
            let foot_px = foot * 1.5;
            assert!(
                (top - (foot_px - 9.0 * size)).abs() <= 0.15,
                "{size}: top {top}"
            );
            assert!(
                (bottom - (foot_px + 6.0 * size)).abs() <= 0.15,
                "{size}: {bottom}"
            );
        }
    }
}
