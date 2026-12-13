//! The Pip-Boy's part of a frame: the wrist screen's place in the window, the screen texture
//! painted before the world and the window overlay after it.

use egui::Vec2;

use super::State;
use super::debug_skip::DebugPass;

impl State {
    /// After the first-person body is posed: the Pip-Boy learns where its wrist screen is.
    pub(super) fn follow_pipboy_wrist(&mut self) {
        let window_px = Vec2::new(self.config.width as f32, self.config.height as f32);
        let projected = self
            .first_person
            .pipboy_screen(self.camera.build_view_projection_matrix(), window_px);
        self.pipboy.set_wrist_screen(projected);
    }

    /// Paints the Pip-Boy while it is open or on its way, before the world is drawn so the wrist
    /// screen shows this frame; darkens the screen once it is down.
    pub(super) fn paint_pipboy_screen(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let open = self.sim.pipboy_snapshot().model.open;
        self.pipboy.sync_open(open);
        if !open && self.sim.pipboy_presence().is_down() {
            self.pipboy.darken_screen(encoder);
            return;
        }
        if self.debug_skip.skips(DebugPass::PipBoy) {
            return;
        }
        let snapshot = self.sim.pipboy_snapshot();
        self.pipboy.paint(
            &self.device,
            &self.queue,
            encoder,
            [self.config.width, self.config.height],
            &self.gpu_profiler,
            &snapshot,
        );
    }

    /// Draws what the Pip-Boy puts over the window: the shell when it is not on the wrist, and
    /// the hint bar.
    pub(super) fn render_pipboy_window(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        shows_interface: bool,
    ) {
        if !shows_interface || self.debug_skip.skips(DebugPass::PipBoy) {
            return;
        }
        self.pipboy.render_window(
            &self.device,
            &self.queue,
            encoder,
            view,
            [self.config.width, self.config.height],
            &self.gpu_profiler,
        );
    }
}
