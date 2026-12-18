//! The frame's pass of the scripted screen fade.

use super::State;
use crate::papyrus::FadeColour;

impl State {
    /// Draws the cover of the screen fade over what the frame holds so far; nothing while the
    /// picture shows whole.
    pub(super) fn render_screen_fade(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
    ) {
        let Some(cover) = self.screen_fade.cover() else {
            return;
        };
        let colour = match cover.colour {
            FadeColour::Black => [0.0; 3],
            FadeColour::White => [1.0; 3],
        };
        let view = self.menu.target_view(target);
        self.menu.render_screen_fade(
            &self.device,
            &self.queue,
            encoder,
            &view,
            (self.config.width, self.config.height),
            colour,
            cover.alpha,
        );
    }
}
