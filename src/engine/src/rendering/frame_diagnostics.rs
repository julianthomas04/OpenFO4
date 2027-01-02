//! The glue between the render `State` and the diagnostics of `OPENFO4_DIAG`: it names where each
//! fact of a frame is read from and forwards key events to the `activate` channel.

use glam::{Vec2, Vec3};
use winit::keyboard::KeyCode;

use super::State;
use super::aim_log::aim_kind;
use super::camera::{Camera, CameraController};
use super::grab_input::AimTarget;
use super::screen_fade::ScreenFade;
use crate::anim::actor::FurniturePhase;
use crate::diag::events::{
    ActivateOutcome, ControlsLive, KeyPress, Synthetic, aimed_outcome, dropped_outcome,
    trace_activate,
};
use crate::diag::frame::{self, FrameClock, FrameSource};
use crate::game_flow::{GameFlow, Phase};
use crate::papyrus::FadeColour;
use crate::sim::{PlayerInput, SimWorld};

/// The objects a frame is read from, each borrowed from where the frame already has it.
pub(super) struct FrameRefs<'a> {
    pub(super) flow: &'a GameFlow,
    pub(super) sim: &'a SimWorld,
    pub(super) camera: &'a Camera,
    pub(super) controller: &'a CameraController,
    pub(super) screen_fade: &'a ScreenFade,
    pub(super) input: PlayerInput,
    pub(super) location: String,
}

impl FrameSource for FrameRefs<'_> {
    fn phase(&self) -> Phase {
        self.flow.phase()
    }

    fn overlay_alpha(&self) -> f32 {
        self.flow.overlay_alpha()
    }

    fn seat(&self) -> FurniturePhase {
        self.sim.player_furniture_phase()
    }

    fn location(&self) -> String {
        self.location.clone()
    }

    fn feet_and_eye(&self) -> Option<(Vec3, Vec3)> {
        self.sim
            .player_body()
            .zip(self.sim.player_eye())
            .map(|(body, eye)| (body.feet, eye))
    }

    fn camera_eye(&self) -> Vec3 {
        self.camera.eye
    }

    fn camera_forward(&self) -> Vec3 {
        self.camera.forward()
    }

    fn look(&self) -> (f32, f32) {
        (self.controller.yaw(), self.controller.pitch())
    }

    fn move_dir(&self) -> Vec2 {
        self.input.move_dir
    }

    fn fade(&self) -> Option<(FadeColour, f32)> {
        self.screen_fade
            .cover()
            .map(|cover| (cover.colour, cover.alpha))
    }
}

/// Traces the platform's key event at `code`, which counts when it is the activate key.
fn trace_key(
    code: KeyCode,
    press: KeyPress,
    outcome: &ActivateOutcome,
    aimed_ref: impl FnOnce() -> Option<String>,
) {
    trace_activate(code == KeyCode::KeyE, press, outcome, aimed_ref);
}

/// Traces an E press the carry controls refused.
fn trace_dropped(
    controls: ControlsLive,
    synthetic: Synthetic,
    press: KeyPress,
    aimed_ref: impl FnOnce() -> Option<String>,
) {
    if let Some(outcome) = dropped_outcome(controls, synthetic) {
        trace_activate(true, press, &outcome, aimed_ref);
    }
}

/// Traces an E press the carry controls took, with what it does to the aim.
fn trace_aim(
    carrying: bool,
    aim: AimTarget,
    press: KeyPress,
    aimed_ref: impl FnOnce() -> Option<String>,
) {
    let outcome = aimed_outcome(carrying, aim_kind(aim).as_deref());
    trace_activate(true, press, &outcome, aimed_ref);
}

impl State {
    /// Writes this frame's lines of the frame channels that are on.
    pub(super) fn trace_frame_diagnostics(&mut self, dt: f32, world_dt: f32) {
        if !self.frame_trace.is_active() {
            return;
        }
        let refs = FrameRefs {
            flow: &self.flow,
            sim: &self.sim,
            camera: &self.camera,
            controller: &self.camera_controller,
            screen_fade: &self.screen_fade,
            input: self.player_input(),
            location: self.describe_location(),
        };
        frame::trace(FrameClock { dt, world_dt }, &refs, &mut self.frame_trace);
    }

    /// Reports what became of a key event on the `activate` channel when it is a fresh E press.
    pub(super) fn trace_press(
        &self,
        is_activate_key: bool,
        press: KeyPress,
        outcome: &ActivateOutcome,
    ) {
        trace_activate(is_activate_key, press, outcome, || self.aimed_ref());
    }

    /// Reports an E press the carry controls refused.
    pub(super) fn trace_dropped_activate(&self, press: KeyPress, synthetic: Synthetic) {
        let controls = ControlsLive(self.carry_controls_live());
        trace_dropped(controls, synthetic, press, || self.aimed_ref());
    }

    /// Reports an E press of the platform's key event at `code`.
    pub(super) fn trace_key_press(
        &self,
        code: KeyCode,
        press: KeyPress,
        outcome: &ActivateOutcome,
    ) {
        trace_key(code, press, outcome, || self.aimed_ref());
    }

    /// Reports an E press the carry controls took, with what it did to the aim.
    pub(super) fn trace_aim_press(&self, press: KeyPress, carrying: bool, aim: AimTarget) {
        trace_aim(carrying, aim, press, || self.aimed_ref());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use glam::{Vec2, Vec3};

    use super::*;
    use crate::anim::actor::tests::test_animator;
    use crate::diag::Channel;
    use crate::diag::test_support::{infos, only, with_config};
    use crate::game_flow::{Readiness, StartMode};
    use crate::papyrus::ScreenFadeRequest;
    use crate::sim::EntityId;
    use crate::sim::mouse_look::tests::original_settings;
    use crate::sim::player_anim::PlayerAnimation;
    use crate::sim::test_world::{SPAWN_AT, flat_world, spawned_at, tick};

    fn revealing_flow() -> GameFlow {
        let mut flow = GameFlow::new(Vec::new(), 1, StartMode::Direct);
        let ready = Readiness {
            full_ring_complete: true,
            world_complete: true,
            player_ready: true,
            ..Readiness::default()
        };
        for _ in 0..20 {
            flow.tick(0.1);
            flow.readiness(ready);
            if flow.phase() != Phase::Loading {
                break;
            }
        }
        flow.tick(0.2);
        flow
    }

    fn camera() -> Camera {
        Camera {
            eye: Vec3::new(1.0, 2.0, 3.0),
            target: Vec3::new(1.0, 2.0, 7.0),
            up: Vec3::Y,
            aspect: 1.0,
            fovy: 60.0,
            znear: 0.1,
            zfar: 100.0,
        }
    }

    fn refs<'a>(
        flow: &'a GameFlow,
        sim: &'a SimWorld,
        camera: &'a Camera,
        controller: &'a CameraController,
        screen_fade: &'a ScreenFade,
    ) -> FrameRefs<'a> {
        FrameRefs {
            flow,
            sim,
            camera,
            controller,
            screen_fade,
            input: PlayerInput {
                move_dir: Vec2::new(0.0, 1.0),
                ..PlayerInput::default()
            },
            location: "interior Test".to_owned(),
        }
    }

    #[test]
    fn frame_refs_read_each_field_from_the_right_object() {
        let flow = revealing_flow();
        let menu = GameFlow::new(Vec::new(), 1, StartMode::Menu);
        let placed = spawned_at(flat_world(), SPAWN_AT);
        let unplaced = flat_world();
        let camera = camera();
        let mut controller = CameraController::new(1.0, 1.0);
        controller.set_look(0.5, -0.25);
        let mut fade = ScreenFade::new();
        fade.request(ScreenFadeRequest {
            fading_out: true,
            colour: FadeColour::White,
            delay_seconds: 0.0,
            duration_seconds: 1.0,
            stay_faded: true,
        });
        fade.advance(0.5);

        let source = refs(&flow, &placed, &camera, &controller, &fade);

        assert_eq!(source.phase(), Phase::Revealing);
        assert_eq!(source.phase(), flow.phase());
        assert_eq!(source.overlay_alpha(), flow.overlay_alpha());
        assert!(source.overlay_alpha() < 1.0, "the reveal has begun to fade");
        assert_eq!(
            refs(&menu, &placed, &camera, &controller, &fade).phase(),
            Phase::MainMenu
        );
        assert_eq!(source.location(), "interior Test");
        assert_eq!(
            source.feet_and_eye(),
            Some((
                placed.player_body().expect("placed").feet,
                placed.player_eye().expect("placed")
            ))
        );
        assert_eq!(
            refs(&flow, &unplaced, &camera, &controller, &fade).feet_and_eye(),
            None
        );
        assert_eq!(source.camera_eye(), Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(source.camera_forward(), Vec3::Z);
        assert_eq!(source.look(), (0.5, -0.25));
        assert_eq!(source.move_dir(), Vec2::new(0.0, 1.0));
        assert_eq!(source.seat(), FurniturePhase::Inactive);
        assert_eq!(
            source.fade(),
            fade.cover().map(|cover| (cover.colour, cover.alpha))
        );
        assert!(matches!(source.fade(), Some((FadeColour::White, alpha)) if alpha > 0.0));
        let clear = ScreenFade::new();
        assert_eq!(
            refs(&flow, &placed, &camera, &controller, &clear).fade(),
            None
        );
    }

    #[test]
    fn frame_refs_read_the_seat_of_the_player_animation() {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        sim.install_player_animation(Box::new(PlayerAnimation::new(
            Box::new(test_animator()),
            HashMap::new(),
            original_settings(),
        )));
        tick(&mut sim, 2);
        sim.begin_furniture_animation(&[]);
        tick(&mut sim, 12);
        let flow = revealing_flow();
        let camera = camera();
        let controller = CameraController::new(1.0, 1.0);
        let fade = ScreenFade::new();

        let seat = refs(&flow, &sim, &camera, &controller, &fade).seat();

        assert_eq!(seat, sim.player_furniture_phase());
        assert_eq!(seat, FurniturePhase::Playing);
    }

    const AIMED: &str = "0000AB:Test.esm";
    const FRESH: KeyPress = KeyPress {
        pressed: true,
        repeat: false,
    };

    fn activate_lines(trace: impl FnOnce()) -> Vec<String> {
        let _guard = with_config(only(Channel::Activate));
        infos(trace)
    }

    fn line(outcome: &str) -> String {
        format!("activate: press outcome={outcome} ref={AIMED}")
    }

    fn aimed() -> String {
        AIMED.to_owned()
    }

    fn key_lines(code: KeyCode) -> Vec<String> {
        activate_lines(|| trace_key(code, FRESH, &ActivateOutcome::Preview, || Some(aimed())))
    }

    fn dropped_lines(controls_live: bool, is_synthetic: bool) -> Vec<String> {
        let controls = ControlsLive(controls_live);
        activate_lines(|| trace_dropped(controls, Synthetic(is_synthetic), FRESH, || Some(aimed())))
    }

    fn aim_lines(carrying: bool) -> Vec<String> {
        let aim = AimTarget::Container(EntityId(5));
        activate_lines(|| trace_aim(carrying, aim, FRESH, || Some(aimed())))
    }

    #[test]
    fn the_activate_key_is_traced() {
        assert_eq!(key_lines(KeyCode::KeyE), [line("preview")]);
    }

    #[test]
    fn another_key_is_not_traced() {
        assert_eq!(key_lines(KeyCode::KeyA), Vec::<String>::new());
    }

    #[test]
    fn a_press_while_the_controls_are_not_live_is_traced_as_not_live() {
        assert_eq!(dropped_lines(false, false), [line("not-live")]);
    }

    #[test]
    fn a_synthetic_press_is_traced_as_synthetic() {
        assert_eq!(dropped_lines(true, true), [line("synthetic")]);
    }

    #[test]
    fn a_refused_repeat_is_not_traced() {
        assert_eq!(dropped_lines(true, false), Vec::<String>::new());
    }

    #[test]
    fn a_press_with_a_carried_body_is_traced_as_carrying() {
        assert_eq!(aim_lines(true), [line("carrying")]);
    }

    #[test]
    fn a_press_with_empty_hands_is_traced_with_the_aimed_kind() {
        assert_eq!(aim_lines(false), [line("aimed:Container")]);
    }
}
