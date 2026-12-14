//! Where the window's pointer and wheel events go: to the Pip-Boy while it is open, else to the
//! game's own handlers. The window's event loop and the shot replay both route through
//! [`route_window_input`], so replayed input reaches exactly what real input reaches.

use winit::event::{MouseScrollDelta, WindowEvent};

use crate::rendering::State;

/// How many pixels of a touchpad scroll count as one wheel line.
const PIXELS_PER_LINE: f32 = 40.0;

/// What routing a window event needs from the renderer state.
pub trait InputTarget {
    fn pipboy_open(&self) -> bool;
    /// Offers `event` to the open Pip-Boy; `true` when it consumed the event.
    fn handle_pipboy_event(&mut self, event: &WindowEvent) -> bool;
    /// Lets the closed Pip-Boy track the cursor, so it opens knowing the pointer.
    fn observe_pipboy_event(&mut self, event: &WindowEvent);
    fn handle_pointer_moved(&mut self, x: f64, y: f64);
    /// `lines` is the wheel's travel, positive away from the user.
    fn handle_wheel(&mut self, lines: f32);
}

impl InputTarget for State {
    fn pipboy_open(&self) -> bool {
        State::pipboy_open(self)
    }

    fn handle_pipboy_event(&mut self, event: &WindowEvent) -> bool {
        State::handle_pipboy_event(self, event)
    }

    fn observe_pipboy_event(&mut self, event: &WindowEvent) {
        State::observe_pipboy_event(self, event);
    }

    fn handle_pointer_moved(&mut self, x: f64, y: f64) {
        State::handle_pointer_moved(self, x, y);
    }

    fn handle_wheel(&mut self, lines: f32) {
        State::handle_wheel(self, lines);
    }
}

/// Gives a window event that the developer UI did not take to the Pip-Boy (open: it may consume
/// the event; closed: it observes the cursor) and, unless the Pip-Boy consumed it, delivers a
/// cursor move or wheel event to the game's handler. Returns whether the Pip-Boy consumed the
/// event. Events the shot replay feeds do not pass the developer UI, which the window offers
/// first.
pub fn route_window_input(target: &mut impl InputTarget, event: &WindowEvent) -> bool {
    if target.pipboy_open() {
        if target.handle_pipboy_event(event) {
            return true;
        }
    } else {
        target.observe_pipboy_event(event);
    }
    match event {
        WindowEvent::CursorMoved { position, .. } => {
            target.handle_pointer_moved(position.x, position.y);
        }
        WindowEvent::MouseWheel { delta, .. } => target.handle_wheel(wheel_lines(*delta)),
        _ => {}
    }
    false
}

fn wheel_lines(delta: MouseScrollDelta) -> f32 {
    match delta {
        MouseScrollDelta::LineDelta(_, lines) => lines,
        MouseScrollDelta::PixelDelta(pixels) => pixels.y as f32 / PIXELS_PER_LINE,
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    pub enum Call {
        PipboyEvent(WindowEvent),
        ObservedByPipboy,
        PointerMoved(f64, f64),
        Wheel(f32),
    }

    /// Records what the routing calls; the Pip-Boy consumes every event it is offered unless
    /// told not to.
    pub struct RecordingTarget {
        pub pipboy_open: bool,
        pub pipboy_consumes: bool,
        pub calls: Vec<Call>,
    }

    impl RecordingTarget {
        pub fn new(pipboy_open: bool) -> Self {
            Self {
                pipboy_open,
                pipboy_consumes: true,
                calls: Vec::new(),
            }
        }
    }

    impl InputTarget for RecordingTarget {
        fn pipboy_open(&self) -> bool {
            self.pipboy_open
        }

        fn handle_pipboy_event(&mut self, event: &WindowEvent) -> bool {
            self.calls.push(Call::PipboyEvent(event.clone()));
            self.pipboy_consumes
        }

        fn observe_pipboy_event(&mut self, _event: &WindowEvent) {
            self.calls.push(Call::ObservedByPipboy);
        }

        fn handle_pointer_moved(&mut self, x: f64, y: f64) {
            self.calls.push(Call::PointerMoved(x, y));
        }

        fn handle_wheel(&mut self, lines: f32) {
            self.calls.push(Call::Wheel(lines));
        }
    }
}

#[cfg(test)]
mod tests {
    use winit::dpi::{PhysicalPosition, PhysicalSize};
    use winit::event::{DeviceId, TouchPhase};

    use super::fake::{Call, RecordingTarget};
    use super::*;

    fn wheel(delta: MouseScrollDelta) -> WindowEvent {
        WindowEvent::MouseWheel {
            device_id: DeviceId::dummy(),
            delta,
            phase: TouchPhase::Moved,
        }
    }

    fn cursor(x: f64, y: f64) -> WindowEvent {
        WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, y),
        }
    }

    #[test]
    fn a_wheel_event_reaches_the_game_while_the_pip_boy_is_closed() {
        let mut target = RecordingTarget::new(false);
        let event = wheel(MouseScrollDelta::LineDelta(0.0, -2.0));
        assert!(!route_window_input(&mut target, &event));
        assert_eq!(target.calls, [Call::ObservedByPipboy, Call::Wheel(-2.0)]);
    }

    #[test]
    fn a_wheel_event_goes_to_the_open_pip_boy_and_stops_there() {
        let mut target = RecordingTarget::new(true);
        let event = wheel(MouseScrollDelta::LineDelta(0.0, 3.0));
        assert!(route_window_input(&mut target, &event));
        assert_eq!(target.calls, [Call::PipboyEvent(event)]);
    }

    #[test]
    fn a_cursor_move_reaches_the_game_while_the_pip_boy_is_closed() {
        let mut target = RecordingTarget::new(false);
        assert!(!route_window_input(&mut target, &cursor(300.0, 40.5)));
        assert_eq!(
            target.calls,
            [Call::ObservedByPipboy, Call::PointerMoved(300.0, 40.5)]
        );
    }

    #[test]
    fn a_cursor_move_goes_to_the_open_pip_boy_and_stops_there() {
        let mut target = RecordingTarget::new(true);
        let event = cursor(300.0, 40.5);
        assert!(route_window_input(&mut target, &event));
        assert_eq!(target.calls, [Call::PipboyEvent(event)]);
    }

    #[test]
    fn an_event_the_open_pip_boy_leaves_goes_on_to_the_game() {
        let mut target = RecordingTarget::new(true);
        target.pipboy_consumes = false;
        assert!(!route_window_input(
            &mut target,
            &wheel(MouseScrollDelta::LineDelta(0.0, 1.0))
        ));
        assert_eq!(target.calls.last(), Some(&Call::Wheel(1.0)));
    }

    #[test]
    fn other_window_events_are_offered_to_the_pip_boy_only() {
        let mut target = RecordingTarget::new(false);
        let event = WindowEvent::Resized(PhysicalSize::new(640, 480));
        assert!(!route_window_input(&mut target, &event));
        assert_eq!(target.calls, [Call::ObservedByPipboy]);
    }

    #[test]
    fn a_touchpad_scroll_counts_forty_pixels_to_the_line() {
        let delta = MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 80.0));
        assert_eq!(wheel_lines(delta), 2.0);
    }
}
