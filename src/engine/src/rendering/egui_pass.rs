//! The egui draw sequence shared by the developer menu and the Pip-Boy screen: tessellate, apply the
//! texture deltas, draw into a colour target (over its content or cleared), free dropped textures.

use wgpu::{CommandEncoder, Device, Queue, TextureView};

use crate::rendering::gpu_profiler::{GpuPass, GpuProfiler, SpanPart};
use crate::rendering::post::tonemap::ui_gamma_format;

/// Drains the pending uploads so the delta is empty by the time it drops;
/// epaint asserts on dropping unapplied deltas.
fn take_texture_updates(
    delta: &mut egui::TexturesDelta,
) -> Vec<(egui::TextureId, egui::epaint::ImageDelta)> {
    std::mem::take(&mut delta.set)
        .into_iter()
        .flat_map(|(id, deltas)| deltas.into_iter().map(move |delta| (id, delta)))
        .collect()
}

fn take_freed_textures(delta: &mut egui::TexturesDelta) -> Vec<egui::TextureId> {
    std::mem::take(&mut delta.free).into_iter().collect()
}

/// One egui context's renderer. egui-wgpu keys managed textures by id per context, so every
/// context needs a renderer of its own.
pub struct EguiPass {
    renderer: egui_wgpu::Renderer,
    target_format: wgpu::TextureFormat,
}

/// Where and how one frame of egui output is drawn.
pub struct EguiTarget<'a> {
    pub label: &'static str,
    pub view: &'a TextureView,
    pub size_in_pixels: [u32; 2],
    pub pixels_per_point: f32,
    /// The profiler span the pass is timed under.
    pub profiled_as: GpuPass,
    /// Clear the target to this colour first instead of drawing over its content (an offscreen
    /// target).
    pub clear: Option<wgpu::Color>,
}

impl EguiPass {
    /// A pass that draws into the swapchain's view without sRGB encoding ([`ui_gamma_format`]), the
    /// view the HUD blends in, so translucent fills and anti-aliased edges blend on the display
    /// values as Flash composites them and not in linear light.
    pub fn in_display_space(device: &Device, surface_format: wgpu::TextureFormat) -> Self {
        Self::new(device, ui_gamma_format(surface_format))
    }

    pub fn new(device: &Device, surface_format: wgpu::TextureFormat) -> Self {
        let renderer = egui_wgpu::Renderer::new(
            device,
            surface_format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                ..Default::default()
            },
        );
        Self {
            renderer,
            target_format: surface_format,
        }
    }

    /// The format of the views this pass draws into; whatever a paint callback of the pass renders
    /// must target the same.
    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    pub fn draw(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        profiler: &GpuProfiler,
        target: &EguiTarget<'_>,
        ctx: &egui::Context,
        full_output: egui::FullOutput,
    ) {
        let tris = ctx.tessellate(full_output.shapes, target.pixels_per_point);

        let mut textures_delta = full_output.textures_delta;
        for (id, image_delta) in take_texture_updates(&mut textures_delta) {
            self.renderer
                .update_texture(device, queue, id, &image_delta);
        }

        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: target.size_in_pixels,
            pixels_per_point: target.pixels_per_point,
        };

        self.renderer
            .update_buffers(device, queue, encoder, &tris, &screen_descriptor);

        {
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(target.label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: target.clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: profiler.render_writes(target.profiled_as, SpanPart::Whole),
                multiview_mask: None,
            });

            self.renderer.render(
                &mut render_pass.forget_lifetime(),
                &tris,
                &screen_descriptor,
            );
        }

        for id in take_freed_textures(&mut textures_delta) {
            self.renderer.free_texture(&id);
        }
    }

    /// Uploads and frees the textures `delta` names at once and leaves it empty, for output that is
    /// drawn later or not at all: its shapes no longer use the textures it frees.
    pub fn apply_textures(
        &mut self,
        device: &Device,
        queue: &Queue,
        delta: &mut egui::TexturesDelta,
    ) {
        for (id, image_delta) in take_texture_updates(delta) {
            self.renderer
                .update_texture(device, queue, id, &image_delta);
        }
        for id in take_freed_textures(delta) {
            self.renderer.free_texture(&id);
        }
    }

    /// Stores a resource that paint callbacks of this pass read while drawing.
    pub fn insert_callback_resource<T: Send + Sync + 'static>(&mut self, resource: T) {
        self.renderer.callback_resources.insert(resource);
    }

    pub fn register_texture(&mut self, device: &Device, view: &TextureView) -> egui::TextureId {
        self.renderer
            .register_native_texture(device, view, wgpu::FilterMode::Linear)
    }

    /// Registers a texture that is drawn well below its native size: sampled trilinearly, so
    /// fine detail comes from the mip chain instead of aliasing.
    pub fn register_mipmapped_texture(
        &mut self,
        device: &Device,
        view: &TextureView,
    ) -> egui::TextureId {
        self.renderer.register_native_texture_with_sampler_options(
            device,
            view,
            wgpu::SamplerDescriptor {
                label: Some("egui_mipmapped_user_image"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::ImageDelta;

    fn one_pixel_delta() -> ImageDelta {
        ImageDelta::full(
            egui::ColorImage::filled([1, 1], egui::Color32::WHITE),
            egui::TextureOptions::default(),
        )
    }

    const SIDE: u32 = 8;
    const WORLD: u8 = 100;
    /// Premultiplied: the colour (0, 60, 0) at alpha 128 of 255.
    const FILL: egui::Color32 = egui::Color32::from_rgba_premultiplied(0, 60, 0, 128);

    /// The green byte a translucent `FILL` leaves over a uniform `WORLD` on an sRGB swapchain
    /// texture, an [`EguiPass::in_display_space`] drawn into the view without sRGB encoding.
    fn green_over_world(test: &str) -> Option<u8> {
        use crate::rendering::gpu_profiler::GpuProfiler;
        use crate::rendering::gpu_test::{extent, read_mip, test_device};

        let surface_format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let (device, queue) = test_device(test)?;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("egui display space target"),
            size: extent(glam::UVec2::splat(SIDE)),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: surface_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[ui_gamma_format(surface_format)],
        });
        let world = vec![WORLD; (SIDE * SIDE * 4) as usize];
        queue.write_texture(
            texture.as_image_copy(),
            &world,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIDE * 4),
                rows_per_image: None,
            },
            texture.size(),
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(ui_gamma_format(surface_format)),
            ..Default::default()
        });
        let side = SIDE as f32;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(side));
        let ctx = egui::Context::default();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |_ui| {
                ctx.layer_painter(egui::LayerId::new(egui::Order::Background, "fill".into()))
                    .rect_filled(screen, 0.0, FILL);
            },
        );
        let mut pass = EguiPass::in_display_space(&device, surface_format);
        let mut profiler = GpuProfiler::new(&device, &queue);
        profiler.begin_frame();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let target = EguiTarget {
            label: "egui display space test",
            view: &view,
            size_in_pixels: [SIDE, SIDE],
            pixels_per_point: 1.0,
            profiled_as: GpuPass::Hud,
            clear: None,
        };
        pass.draw(
            &device,
            &queue,
            &mut encoder,
            &profiler,
            &target,
            &ctx,
            output,
        );
        queue.submit(std::iter::once(encoder.finish()));

        let pixels = read_mip(&device, &queue, &texture, 0, glam::UVec2::splat(SIDE), 4);
        let centre = ((SIDE / 2 * SIDE + SIDE / 2) * 4) as usize;
        Some(pixels[centre + 1])
    }

    #[test]
    fn a_display_space_pass_blends_a_translucent_fill_on_the_encoded_values() {
        let Some(green) = green_over_world("egui display space") else {
            return;
        };

        let alpha = f32::from(FILL.a()) / 255.0;
        let encoded_blend = f32::from(FILL.g()) + (1.0 - alpha) * f32::from(WORLD);
        assert!(
            (f32::from(green) - encoded_blend).abs() <= 1.5,
            "{green} against {encoded_blend}"
        );
    }

    #[test]
    fn draining_applies_every_delta_and_leaves_the_delta_droppable() {
        let mut delta = egui::TexturesDelta::default();
        delta.push(egui::TextureId::Managed(0), one_pixel_delta());
        delta.push(egui::TextureId::Managed(1), one_pixel_delta());
        delta.free(egui::TextureId::Managed(2));

        let updates = take_texture_updates(&mut delta);
        let freed = take_freed_textures(&mut delta);

        assert_eq!(updates.len(), 2);
        assert_eq!(freed, vec![egui::TextureId::Managed(2)]);
        assert!(delta.is_empty());
        drop(delta);
    }
}
