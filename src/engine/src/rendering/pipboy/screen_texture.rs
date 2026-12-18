//! The texture the Pip-Boy's screen shows: the shell is painted into it each frame, and the wrist
//! model's screen glows with it through the bindless texture array, over the screen's own lit
//! glass.

use std::sync::Arc;

use egui::Vec2;
use glam::Vec3;

use crate::assets::types::material_name::{MaterialName, MaterialNameError};
use crate::rendering::gpu_driven::TextureHandle;
use crate::rendering::skinning::materials::{
    CharacterGpuContext, RuntimeGlow, resolve_material_with_glow,
};
use crate::rendering::texture_streaming::residency::TextureResidency;
use crate::rendering::ui_colour::linear_to_srgb_u8;

/// Pixel size of the screen texture: about the shell stage's 876 x 700 proportions at a height that
/// keeps the smallest text legible when the screen fills the view.
pub const SCREEN_TEXTURE_SIZE: [u32; 2] = [1280, 1024];
/// The texture array key of the screen texture; no file has this name.
const SCREEN_TEXTURE_KEY: &str = "<pipboy screen>";
/// The converted material of the Pip-Boy model's `Screen:0` (`PipBoyScreen.BGSM`): the dark glass
/// (`PipBoyScreen_d.dds`, flat normal), its specular, and its constant emission `141E14` x 1.
pub const SCREEN_SOURCE_MATERIAL: &str = "animobjects/pipboy/pipboyscreen_d.dds|shared/flatflat_n.dds|sc:FFFFFF|sm:0.3|sg:0.5|fp:5|em:141E14|emm:1|src:materials/animobjects/pipboy/pipboyscreen.bgsm";
/// How strongly the interface glows on the screen. Assumption: 1.0 (the earlier value); the
/// original's value has no clean source yet (not among the game settings the runtime dump reads).
const SCREEN_EMIT_INTENSITY: f32 = 1.0;

#[derive(Debug, thiserror::Error)]
pub enum ScreenTextureError {
    #[error("the texture array is full; the Pip-Boy screen has no slot")]
    TextureArrayFull,
    #[error("the Pip-Boy screen material: {0}")]
    Material(#[from] MaterialNameError),
}

/// The screen's render target: drawn through a view of the format the egui renderer was made for,
/// sampled through an sRGB view so the material reads linear colour either way.
pub struct ScreenTexture {
    texture: wgpu::Texture,
    render_view: wgpu::TextureView,
    sample_view: Arc<wgpu::TextureView>,
    /// The render view stores sRGB-encoded values, so a clear colour is given encoded.
    render_view_is_srgb: bool,
    slot: Option<TextureHandle>,
    /// The screen material's own textures (the glass). No rig holds the screen's material, so
    /// the screen holds them, and reports their demand itself: a texture nobody demands stays the
    /// white placeholder.
    texture_refs: Vec<TextureHandle>,
    /// The linear colour where the interface paints nothing: the screen material's own emission
    /// divided by the interface's glow, so the glass emits what the material asks for there.
    background: Vec3,
}

impl ScreenTexture {
    pub fn new(device: &wgpu::Device, render_format: wgpu::TextureFormat) -> Self {
        let sample_format = render_format.add_srgb_suffix();
        let view_formats: &[wgpu::TextureFormat] = if render_format == sample_format {
            &[]
        } else {
            &[render_format]
        };
        let [width, height] = SCREEN_TEXTURE_SIZE;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pipboy_screen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: sample_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats,
        });
        let view = |format| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(format),
                ..Default::default()
            })
        };
        Self {
            render_view: view(render_format),
            sample_view: Arc::new(view(sample_format)),
            render_view_is_srgb: render_format.is_srgb(),
            texture,
            slot: None,
            texture_refs: Vec::new(),
            background: Vec3::ZERO,
        }
    }

    pub fn render_view(&self) -> &wgpu::TextureView {
        &self.render_view
    }

    #[cfg(test)]
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    pub fn size(&self) -> [u32; 2] {
        [self.texture.width(), self.texture.height()]
    }

    pub fn size_px(&self) -> Vec2 {
        let [width, height] = self.size();
        Vec2::new(width as f32, height as f32)
    }

    /// The colour to clear the texture to before the interface is painted, as the render view
    /// takes it.
    pub fn clear_color(&self) -> wgpu::Color {
        let channel = |linear: f32| {
            if self.render_view_is_srgb {
                f64::from(linear)
            } else {
                f64::from(linear_to_srgb_u8(linear)) / 255.0
            }
        };
        wgpu::Color {
            r: channel(self.background.x),
            g: channel(self.background.y),
            b: channel(self.background.z),
            a: 1.0,
        }
    }

    /// Puts the texture into the bindless array (once) and registers the screen material: the
    /// model's own screen material, glowing with this texture; returns the material id.
    pub fn register_material(
        &mut self,
        gpu: &mut CharacterGpuContext,
    ) -> Result<u32, ScreenTextureError> {
        let source = MaterialName::parse(SCREEN_SOURCE_MATERIAL)?;
        let slot = match self.slot {
            Some(handle) => handle,
            None => *self.slot.insert(
                gpu.texture_array
                    .acquire(SCREEN_TEXTURE_KEY, Arc::clone(&self.sample_view), 0)
                    .ok_or(ScreenTextureError::TextureArrayFull)?,
            ),
        };
        self.background = background(&source);
        let glow = RuntimeGlow {
            key: SCREEN_TEXTURE_KEY,
            slot: slot.slot,
            emission: SCREEN_EMIT_INTENSITY,
        };
        let resolved = resolve_material_with_glow(&source, glow, gpu);
        let previous = std::mem::replace(&mut self.texture_refs, resolved.texture_refs);
        gpu.release_textures(&previous);
        Ok(resolved.material_id)
    }

    /// Asks for the glass's textures at full detail, as the characters do; call every frame.
    pub fn note_texture_demand(&self, residency: &mut TextureResidency) {
        for handle in &self.texture_refs {
            residency.note_demand(handle.slot, f32::INFINITY);
        }
    }
}

/// The texture colour under no interface that makes the glass emit the screen material's own
/// emission once multiplied by the interface's glow.
fn background(source: &MaterialName) -> Vec3 {
    source.surface.emissive / SCREEN_EMIT_INTENSITY
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::cube_array::CubeArray;
    use crate::rendering::gpu_driven::{MaterialRegistry, TextureArray};
    use crate::rendering::gpu_test::test_device;
    use crate::rendering::lighting::cell_lighting::srgb8_to_linear;
    use crate::rendering::texture_streaming::ResidencyPolicy;

    #[test]
    fn where_nothing_is_painted_the_glass_emits_the_screen_materials_own_emission() {
        let source = MaterialName::parse(SCREEN_SOURCE_MATERIAL).unwrap();
        let emitted = background(&source) * SCREEN_EMIT_INTENSITY;
        assert!(
            emitted.abs_diff_eq(srgb8_to_linear([0x14, 0x1E, 0x14]), 1e-6),
            "{emitted}"
        );
    }

    #[test]
    fn the_source_material_is_the_lit_dark_glass_with_its_specular() {
        let source = MaterialName::parse(SCREEN_SOURCE_MATERIAL).unwrap();
        assert_eq!(
            source.diffuse_path.as_deref(),
            Some("textures\\animobjects/pipboy/pipboyscreen_d.dds")
        );
        assert_eq!(source.glow_path, None);
        assert!(source.surface.specular_enabled);
        assert!((source.surface.specular_mult - 0.3).abs() < 1e-6);
        assert!((source.surface.smoothness - 0.5).abs() < 1e-6);
    }

    #[test]
    #[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
    fn the_source_material_is_the_installed_pipboy_screens() {
        let assets = crate::assets::resolve_asset_root(
            &crate::assets::AssetRootEnv::from_process(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation");
        let model = assets.join("meshes/Pipboy/CharacterAssets/Pipboy.glb");
        let gltf = gltf::Gltf::open(&model).expect("the Pip-Boy model");
        let screen = gltf
            .document
            .nodes()
            .find(|node| node.name() == Some("Screen:0"))
            .and_then(|node| node.mesh())
            .expect("the Pip-Boy model has its screen");
        let names: Vec<Option<&str>> = screen
            .primitives()
            .map(|primitive| primitive.material().name())
            .collect();
        assert_eq!(names, [Some(SCREEN_SOURCE_MATERIAL)]);
    }

    #[test]
    fn the_glass_textures_are_demanded_so_they_leave_the_white_placeholder() {
        let Some((device, queue)) = test_device("the_glass_textures_are_demanded") else {
            return;
        };
        let mut texture_array = TextureArray::new(&device, &queue);
        let mut residency = TextureResidency::new(
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 16,
            },
            "no-such-asset-root",
        );
        let mut material_registry = MaterialRegistry::new(&device);
        let mut cube_array = CubeArray::new(&device, &queue, std::path::Path::new(""));
        let mut gpu = CharacterGpuContext {
            device: &device,
            queue: &queue,
            texture_array: &mut texture_array,
            residency: &mut residency,
            material_registry: &mut material_registry,
            cube_array: &mut cube_array,
        };
        let mut screen = ScreenTexture::new(&device, wgpu::TextureFormat::Bgra8UnormSrgb);
        screen.register_material(&mut gpu).unwrap();

        screen.note_texture_demand(&mut residency);

        let source = MaterialName::parse(SCREEN_SOURCE_MATERIAL).unwrap();
        let glass = texture_array
            .try_add_ref(source.diffuse_path.as_deref().unwrap())
            .expect("the glass texture is in the array");
        assert_eq!(residency.sweep_demand(glass.slot), f32::INFINITY);
    }
}
