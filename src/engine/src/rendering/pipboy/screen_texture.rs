//! The texture the Pip-Boy's screen shows: the shell is painted into it each frame, and the wrist
//! model's screen samples it through the bindless texture array as a glowing surface.

use std::sync::Arc;

use egui::Vec2;
use glam::Vec3;

use crate::rendering::gpu_driven::{
    BLACK_SLOT, FLAT_NORMAL_SLOT, GpuMaterial, MaterialKey, MaterialSlots, SurfaceParams,
    TextureHandle, WHITE_SLOT,
};
use crate::rendering::skinning::materials::CharacterGpuContext;

/// Pixel size of the screen texture: about the shell stage's 876 x 700 proportions at a height that
/// keeps the smallest text legible when the screen fills the view.
pub const SCREEN_TEXTURE_SIZE: [u32; 2] = [1280, 1024];
/// The texture array key of the screen texture; no file has this name.
const SCREEN_TEXTURE_KEY: &str = "<pipboy screen>";
/// Linear emission of a fully lit pixel of the screen, so the interface glows like the original's
/// screen whatever the scene's light.
const SCREEN_EMISSIVE: f32 = 1.0;
/// Specular multiplier, smoothness and fresnel power of the original screen material
/// (`pipboyscreen.bgsm`), so the glass still catches the light.
const SCREEN_SPECULAR: f32 = 0.3;
const SCREEN_SMOOTHNESS: f32 = 0.5;
const SCREEN_FRESNEL_POWER: f32 = 5.0;

#[derive(Debug, thiserror::Error)]
pub enum ScreenTextureError {
    #[error("the texture array is full; the Pip-Boy screen has no slot")]
    TextureArrayFull,
}

/// The screen's render target: drawn through a view of the format the egui renderer was made for,
/// sampled through an sRGB view so the material reads linear colour either way.
pub struct ScreenTexture {
    texture: wgpu::Texture,
    render_view: wgpu::TextureView,
    sample_view: Arc<wgpu::TextureView>,
    slot: Option<TextureHandle>,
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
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
            texture,
            slot: None,
        }
    }

    pub fn render_view(&self) -> &wgpu::TextureView {
        &self.render_view
    }

    pub fn size(&self) -> [u32; 2] {
        [self.texture.width(), self.texture.height()]
    }

    pub fn size_px(&self) -> Vec2 {
        let [width, height] = self.size();
        Vec2::new(width as f32, height as f32)
    }

    /// Puts the texture into the bindless array (once) and registers the screen material that
    /// glows with it; returns the material id.
    pub fn register_material(
        &mut self,
        gpu: &mut CharacterGpuContext,
    ) -> Result<u32, ScreenTextureError> {
        let slot = match self.slot {
            Some(handle) => handle,
            None => *self.slot.insert(
                gpu.texture_array
                    .acquire(SCREEN_TEXTURE_KEY, Arc::clone(&self.sample_view), 0)
                    .ok_or(ScreenTextureError::TextureArrayFull)?,
            ),
        };
        let surface = screen_surface();
        let material = GpuMaterial::new(screen_slots(slot.slot), &surface, None, None);
        let key = MaterialKey::new(
            None,
            None,
            None,
            Some(SCREEN_TEXTURE_KEY),
            &surface,
            None,
            None,
        );
        Ok(gpu.material_registry.get_or_insert(&key, material))
    }
}

fn screen_surface() -> SurfaceParams {
    SurfaceParams {
        specular_enabled: true,
        specular_color: [255, 255, 255],
        specular_mult: SCREEN_SPECULAR,
        smoothness: SCREEN_SMOOTHNESS,
        fresnel_power: SCREEN_FRESNEL_POWER,
        emissive: Vec3::splat(SCREEN_EMISSIVE),
    }
}

/// A black base, so only the interface's own light and the glass's reflection show.
fn screen_slots(screen_slot: u32) -> MaterialSlots {
    MaterialSlots {
        diffuse: BLACK_SLOT,
        normal: FLAT_NORMAL_SLOT,
        specular: WHITE_SLOT,
        glow: screen_slot,
        env_mask: WHITE_SLOT,
        palette: WHITE_SLOT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_glows_with_its_texture_over_a_black_base() {
        let slots = screen_slots(42);
        assert_eq!((slots.glow, slots.diffuse), (42, BLACK_SLOT));
        let material = GpuMaterial::new(slots, &screen_surface(), None, None);
        assert_eq!(material.glow_index, 42);
        assert_eq!(material.emissive[..3], [SCREEN_EMISSIVE; 3]);
    }
}
