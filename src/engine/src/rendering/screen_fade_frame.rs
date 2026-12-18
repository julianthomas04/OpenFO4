//! The frame's pass of the scripted screen fade.

use super::State;
use super::menu::OverlayForeground;
use crate::papyrus::FadeColour;

impl State {
    /// Draws the cover of the screen fade over what the frame holds so far, under the HUD, and
    /// with a black cover the busy glyph of the loading screen; nothing while the picture shows
    /// whole. The glyph is left out while the loading overlay is up, which draws its own.
    pub(super) fn render_screen_fade(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        loading_overlay_up: bool,
    ) {
        let Some(cover) = self.screen_fade.cover() else {
            return;
        };
        let colour = match cover.colour {
            FadeColour::Black => [0.0; 3],
            FadeColour::White => [1.0; 3],
        };
        let view = self.menu.target_view(target);
        let framebuffer = (self.config.width, self.config.height);
        self.menu.render_screen_fade(
            &self.device,
            &self.queue,
            encoder,
            &view,
            framebuffer,
            colour,
            cover.alpha,
        );
        let glyph_opacity = cover.busy_glyph_opacity();
        if glyph_opacity > 0.0 && !loading_overlay_up {
            self.menu.render_foreground(
                &self.device,
                &self.queue,
                encoder,
                &view,
                framebuffer,
                OverlayForeground {
                    alpha: glyph_opacity,
                    loading_seconds: Some(cover.seconds),
                    panel: None,
                },
            );
        }
    }
}
