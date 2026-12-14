//! The engine side of the replay: feeds each frame's input through the paths real input takes and
//! hands rendered frames to the recorder.

use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::keyboard::KeyCode;

use super::key_names::key_name;
use super::schedule::{Action, FrameInput, MouseAction};
use super::timeline::{AngleAxis, RecordEdge};
use super::{Replay, ReplayError, trace};
use crate::bethesda_space::yaw_from_rotation_z;
use crate::platform::window_routing::{InputTarget, route_window_input};
use crate::rendering::State;
use crate::rendering::frame_capture::FrameReadback;
use crate::rendering::shot::{Progress, ShotError};

fn wheel_event(lines: f32) -> WindowEvent {
    WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: MouseScrollDelta::LineDelta(0.0, lines),
        phase: TouchPhase::Moved,
    }
}

fn pointer_event(x: f64, y: f64) -> WindowEvent {
    WindowEvent::CursorMoved {
        device_id: DeviceId::dummy(),
        position: PhysicalPosition::new(x, y),
    }
}

/// Delivers one wheel notch or cursor position as the window would, through the routing real
/// events take; returns the name and detail the input log records.
fn inject_mouse(target: &mut impl InputTarget, action: MouseAction) -> (&'static str, String) {
    match action {
        MouseAction::Wheel { lines } => {
            route_window_input(target, &wheel_event(lines as f32));
            ("wheel", lines.to_string())
        }
        MouseAction::Pointer { x, y } => {
            route_window_input(target, &pointer_event(x, y));
            ("pointer", format!("{x} {y}"))
        }
    }
}

impl State {
    fn replay_mut(&mut self) -> Option<&mut Replay> {
        match &mut self.shot.as_mut()?.progress {
            Progress::Replaying(replay) => Some(replay),
            _ => None,
        }
    }

    /// Whether a replay drives the player, so real keyboard, mouse and focus events are ignored.
    pub fn replay_owns_input(&self) -> bool {
        self.shot
            .as_ref()
            .is_some_and(|shot| matches!(shot.progress, Progress::Replaying(_)))
    }

    /// Advances the replay by this frame and applies the input the frame reaches; returns the
    /// frame time the rest of the update uses: the fixed step when one is set, else `measured`.
    pub(in crate::rendering) fn replay_frame(&mut self, measured_dt: f32) -> f32 {
        let Some(replay) = self.replay_mut() else {
            return measured_dt;
        };
        let dt = replay.fixed_dt.unwrap_or(f64::from(measured_dt));
        replay.now_s += dt;
        replay.frame_dt_s = dt;
        let now_s = replay.now_s;
        let input = replay.scheduler.advance_to(now_s);
        let look_before = self.look_degrees();
        if let Err(error) = self.apply_replay_input(now_s, input) {
            self.fail_replay(error);
        }
        let look_after = self.look_degrees();
        if let Some(replay) = self.replay_mut() {
            replay.look_delta_deg = (look_after.0 - look_before.0, look_after.1 - look_before.1);
        }
        dt as f32
    }

    /// The view's yaw (increasing to the right) and pitch (increasing up), degrees.
    fn look_degrees(&self) -> (f32, f32) {
        (
            self.camera_controller.yaw().to_degrees(),
            self.camera_controller.pitch().to_degrees(),
        )
    }

    fn apply_replay_input(&mut self, now_s: f64, input: FrameInput) -> Result<(), ReplayError> {
        for action in input.actions {
            match action {
                Action::Key { code, pressed } => {
                    self.inject_key(code, pressed);
                    let event = if pressed { "key_down" } else { "key_up" };
                    self.log_replay_event(now_s, event, &key_name(code))?;
                }
                Action::Angle { axis, degrees } => {
                    self.set_replay_angle(axis, degrees);
                    let axis_name = match axis {
                        AngleAxis::X => "x",
                        AngleAxis::Z => "z",
                    };
                    self.log_replay_event(now_s, "angle", &format!("{axis_name} {degrees}"))?;
                }
                Action::Mouse(mouse) => {
                    let (event, detail) = inject_mouse(self, mouse);
                    self.log_replay_event(now_s, event, &detail)?;
                }
                Action::Record(RecordEdge::Start) => {
                    let name = self.replay_recorder()?.start_segment()?;
                    self.log_replay_event(now_s, "segment_start", &name)?;
                }
                Action::Record(RecordEdge::Stop) => {
                    self.replay_recorder()?.stop_segment()?;
                    self.log_replay_event(now_s, "segment_end", "")?;
                }
                Action::Screenshot(name) => {
                    self.log_replay_event(now_s, "screenshot_begin", &name)?;
                    if let Some(replay) = self.replay_mut() {
                        replay.screenshots_due.push(name);
                    }
                }
                Action::End => {
                    self.log_replay_event(now_s, "end", "")?;
                    if let Some(replay) = self.replay_mut() {
                        replay.ended = true;
                    }
                }
            }
        }
        if input.look_right_deg != 0.0 || input.look_up_deg != 0.0 {
            let event = if self.inject_look(input.look_right_deg, input.look_up_deg) {
                "look"
            } else {
                "look_ignored"
            };
            let detail = format!("{:.6} {:.6}", input.look_right_deg, input.look_up_deg);
            self.log_replay_event(now_s, event, &detail)?;
        }
        Ok(())
    }

    fn replay_recorder(&mut self) -> Result<&mut super::recorder::Recorder, ReplayError> {
        self.replay_mut().ok_or(ReplayError::Finished)?.recorder()
    }

    fn log_replay_event(
        &mut self,
        now_s: f64,
        event: &str,
        detail: &str,
    ) -> Result<(), ReplayError> {
        Ok(self.replay_recorder()?.log_event(now_s, event, detail)?)
    }

    /// A key as the window would deliver it: to the Pip-Boy while it is open, else to the game.
    fn inject_key(&mut self, code: KeyCode, pressed: bool) {
        if code == KeyCode::Tab && self.handle_pipboy_key(pressed, false, false) {
            return;
        }
        if self.pipboy_open() {
            self.track_walk_key(code, pressed);
            self.pipboy
                .handle_key(code, pressed, &self.sim.pipboy_snapshot());
            self.flush_pipboy_actions();
        } else {
            self.handle_key(code, pressed, false, false);
        }
    }

    /// Turns the view as raw mouse motion would, converted to mouse counts at the controller's
    /// sensitivity. Mouse look is off where real motion would not turn the view either (Pip-Boy,
    /// menus, loading screen preview); the OS cursor capture alone is skipped, since an unattended
    /// shot leaves the cursor free. Returns whether the view turned.
    fn inject_look(&mut self, right_deg: f64, up_deg: f64) -> bool {
        let look_live = !self.pipboy_open()
            && self.flow.gameplay_input_enabled()
            && !self.loading_screen_preview_open();
        if look_live {
            let radians_per_count = f64::from(self.camera_controller.sensitivity());
            self.camera_controller.handle_mouse(
                right_deg.to_radians() / radians_per_count,
                -up_deg.to_radians() / radians_per_count,
            );
        }
        look_live
    }

    /// Sets one axis of the view as `player.setangle` does: x pitches down, z is the heading.
    fn set_replay_angle(&mut self, axis: AngleAxis, degrees: f64) {
        let radians = degrees.to_radians() as f32;
        let (yaw, pitch) = match axis {
            AngleAxis::X => (self.camera_controller.yaw(), -radians),
            AngleAxis::Z => (yaw_from_rotation_z(radians), self.camera_controller.pitch()),
        };
        self.camera_controller.set_look(yaw, pitch);
    }

    /// Whether the frame being rendered is to be read back for the replay.
    pub(in crate::rendering) fn replay_wants_frame(&self) -> bool {
        match self.shot.as_ref().map(|shot| &shot.progress) {
            Some(Progress::Replaying(replay)) => replay.wants_frame(),
            _ => false,
        }
    }

    /// Writes the frame read back for the replay, if any, and finishes the replay after the frame
    /// of its `end`.
    pub(in crate::rendering) fn finish_replay_frame(&mut self, readback: Option<FrameReadback>) {
        if !self.replay_owns_input() {
            return;
        }
        let written = readback.map_or(Ok(()), |readback| self.write_replay_frame(readback));
        let finished = match written {
            Ok(()) => self.finish_replay_if_ended(),
            Err(error) => Err(error),
        };
        if let Err(error) = finished {
            self.fail_replay(error);
        }
    }

    fn write_replay_frame(&mut self, readback: FrameReadback) -> Result<(), ReplayError> {
        let image = readback.finish(&self.device)?;
        let trace = trace::read_row(self)?;
        let sim_steps = self.sim.stats().steps_last_tick;
        let replay = self.replay_mut().ok_or(ReplayError::Finished)?;
        let stamp = replay.stamp(sim_steps);
        let screenshots = std::mem::take(&mut replay.screenshots_due);
        let recorder = replay.recorder()?;
        for name in &screenshots {
            recorder.save_screenshot(name, image.clone())?;
            recorder.log_event(stamp.time_s, "screenshot_end", name)?;
        }
        if recorder.recording() {
            recorder.record_frame(stamp, &trace, image)?;
        }
        Ok(())
    }

    fn finish_replay_if_ended(&mut self) -> Result<(), ReplayError> {
        let Some(replay) = self.replay_mut().filter(|replay| replay.ended) else {
            return Ok(());
        };
        let recorder = replay.recorder.take().ok_or(ReplayError::Finished)?;
        recorder.finish()?;
        tracing::info!("replay: finished");
        if let Some(shot) = self.shot.as_mut() {
            shot.progress = Progress::Written;
        }
        self.quit_requested = true;
        Ok(())
    }

    /// Ends the replay; the next update ends the game with `error`.
    fn fail_replay(&mut self, error: ReplayError) {
        if let Some(shot) = self.shot.as_mut() {
            shot.progress = Progress::Failed(ShotError::Replay(error));
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::Pos2;
    use winit::event::{MouseScrollDelta, WindowEvent};

    use super::{inject_mouse, pointer_event, wheel_event};
    use crate::platform::window_routing::fake::{Call, RecordingTarget};
    use crate::rendering::pipboy::input::{InputTranslator, ShellInput};
    use crate::rendering::pipboy::stage::StageFit;
    use crate::rendering::pipboy::tab::NavInput;
    use crate::rendering::shot::replay::schedule::MouseAction;

    fn fit() -> StageFit {
        StageFit {
            scale: 2.0,
            origin_px: Pos2::new(100.0, 0.0),
        }
    }

    #[test]
    fn the_wheel_event_carries_its_lines_as_the_window_delivers_a_notch() {
        let WindowEvent::MouseWheel { delta, .. } = wheel_event(-2.5) else {
            panic!("not a wheel event");
        };
        assert_eq!(delta, MouseScrollDelta::LineDelta(0.0, -2.5));
    }

    #[test]
    fn the_pip_boy_scrolls_by_a_replayed_wheel_as_by_a_real_notch() {
        let mut translator = InputTranslator::default();
        let translated = translator.translate(&wheel_event(3.0), &fit());
        assert!(translated.consumed);
        assert_eq!(
            translated.inputs,
            [ShellInput::Nav(NavInput::Scrolled(3.0))]
        );
    }

    #[test]
    fn the_pip_boy_sees_a_replayed_pointer_at_its_window_pixels() {
        let mut translator = InputTranslator::default();
        let translated = translator.translate(&pointer_event(300.0, 40.0), &fit());
        assert!(translated.consumed);
        assert_eq!(
            translated.inputs,
            [ShellInput::Nav(NavInput::PointerMoved(Pos2::new(
                100.0, 20.0
            )))]
        );
    }

    #[test]
    fn a_replayed_wheel_reaches_the_games_wheel_handler() {
        let mut target = RecordingTarget::new(false);
        let logged = inject_mouse(&mut target, MouseAction::Wheel { lines: -1.5 });
        assert_eq!(target.calls, [Call::ObservedByPipboy, Call::Wheel(-1.5)]);
        assert_eq!(logged, ("wheel", "-1.5".to_owned()));
    }

    #[test]
    fn a_replayed_pointer_reaches_the_games_pointer_handler() {
        let mut target = RecordingTarget::new(false);
        let logged = inject_mouse(&mut target, MouseAction::Pointer { x: 640.0, y: 360.5 });
        assert_eq!(
            target.calls,
            [Call::ObservedByPipboy, Call::PointerMoved(640.0, 360.5)]
        );
        assert_eq!(logged, ("pointer", "640 360.5".to_owned()));
    }

    #[test]
    fn replayed_wheel_and_pointer_go_to_the_open_pip_boy_alone() {
        let mut target = RecordingTarget::new(true);
        inject_mouse(&mut target, MouseAction::Wheel { lines: 2.0 });
        inject_mouse(&mut target, MouseAction::Pointer { x: 5.0, y: 6.0 });
        assert_eq!(
            target.calls,
            [
                Call::PipboyEvent(wheel_event(2.0)),
                Call::PipboyEvent(pointer_event(5.0, 6.0)),
            ]
        );
    }
}
