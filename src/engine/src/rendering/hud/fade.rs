//! The opacity of a widget that fades in and out as a whole: a hold of rendered frames after its
//! target changes, then a linear ramp that runs on the clock, each with its own ramp per direction.

/// How one direction of a fade runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FadeTiming {
    /// The rendered frames, the one on which the target changed included, that keep the old
    /// opacity after the target changed from a settled state, whatever their length.
    pub hold_frames: u32,
    /// Seconds a ramp over the whole range from 0 to 1 (or 1 to 0) takes.
    pub ramp: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Fade {
    show: FadeTiming,
    hide: FadeTiming,
    opacity: f32,
    shown: bool,
    hold_left: u32,
}

impl Fade {
    /// A fade that starts hidden.
    pub fn new(show: FadeTiming, hide: FadeTiming) -> Self {
        Self {
            show,
            hide,
            opacity: 0.0,
            shown: false,
            hold_left: 0,
        }
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Whether the widget has faded out and wants to be shown no more.
    pub fn is_gone(&self) -> bool {
        !self.shown && self.opacity <= 0.0
    }

    /// Puts the fade at the settled opacity of `shown`, with no hold and no ramp.
    pub fn settle(&mut self, shown: bool) {
        self.shown = shown;
        self.opacity = if shown { 1.0 } else { 0.0 };
        self.hold_left = 0;
    }

    /// Advances by one rendered frame of `dt` seconds towards `shown`. A change of target from a
    /// settled state holds the old opacity for the new direction's hold frames, the frame of the
    /// change first, then the ramp advances by each frame's `dt`; a change while the opacity has
    /// not settled (a hold or a ramp in progress) ramps back from the current opacity at once.
    pub fn advance(&mut self, shown: bool, dt: f32) {
        if shown != self.shown {
            let settled = if self.shown {
                self.opacity >= 1.0
            } else {
                self.opacity <= 0.0
            };
            self.shown = shown;
            self.hold_left = if settled {
                self.timing().hold_frames
            } else {
                0
            };
        }
        if self.hold_left > 0 {
            self.hold_left -= 1;
            return;
        }
        let step = dt / self.timing().ramp;
        self.opacity = if self.shown {
            (self.opacity + step).min(1.0)
        } else {
            (self.opacity - step).max(0.0)
        };
    }

    fn timing(&self) -> FadeTiming {
        if self.shown { self.show } else { self.hide }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_layout::test_support::assert_close;

    const SHOW: FadeTiming = FadeTiming {
        hold_frames: 2,
        ramp: 1.0,
    };
    const HIDE: FadeTiming = FadeTiming {
        hold_frames: 3,
        ramp: 0.5,
    };

    fn new_fade() -> Fade {
        Fade::new(SHOW, HIDE)
    }

    fn settled_shown() -> Fade {
        let mut fade = new_fade();
        fade.settle(true);
        fade
    }

    #[test]
    fn showing_holds_the_old_opacity_for_the_hold_frames_at_any_frame_length() {
        for dt in [0.0, 0.001, 0.0167, 0.2, 5.0] {
            let mut fade = new_fade();
            fade.advance(true, dt);
            fade.advance(true, dt);
            assert_close(fade.opacity(), 0.0);
            fade.advance(true, 0.25);
            assert_close(fade.opacity(), 0.25);
        }
    }

    #[test]
    fn hiding_holds_the_old_opacity_for_the_hold_frames_at_any_frame_length() {
        for dt in [0.0, 0.001, 0.0167, 0.2, 5.0] {
            let mut fade = settled_shown();
            for _ in 0..3 {
                fade.advance(false, dt);
                assert_close(fade.opacity(), 1.0);
            }
            fade.advance(false, 0.25);
            assert_close(fade.opacity(), 0.5);
        }
    }

    #[test]
    fn the_ramp_runs_on_the_clock_so_equal_time_in_fewer_frames_reaches_the_same_opacity() {
        let mut fast = new_fade();
        let mut slow = new_fade();
        for _ in 0..2 {
            fast.advance(true, 0.0);
            slow.advance(true, 0.0);
        }
        for _ in 0..8 {
            fast.advance(true, 0.05);
        }
        for _ in 0..2 {
            slow.advance(true, 0.2);
        }
        assert_close(fast.opacity(), 0.4);
        assert_close(slow.opacity(), 0.4);
    }

    #[test]
    fn the_ramp_reaches_full_and_empty_and_stops_there() {
        let mut fade = new_fade();
        for _ in 0..2 {
            fade.advance(true, 0.0);
        }
        fade.advance(true, 5.0);
        assert_close(fade.opacity(), 1.0);
        for _ in 0..3 {
            fade.advance(false, 0.0);
        }
        fade.advance(false, 5.0);
        assert_close(fade.opacity(), 0.0);
        assert!(fade.is_gone());
    }

    #[test]
    fn a_reversal_during_a_hold_changes_nothing_and_holds_the_new_direction_in_turn() {
        let mut fade = settled_shown();
        fade.advance(false, 0.1);
        fade.advance(true, 0.1);
        assert_close(fade.opacity(), 1.0);
        let mut fade = new_fade();
        fade.advance(true, 0.1);
        fade.advance(false, 0.1);
        assert_close(fade.opacity(), 0.0);
        assert!(fade.is_gone());
    }

    #[test]
    fn a_reversal_mid_ramp_turns_from_the_current_opacity_with_no_new_hold() {
        let mut fade = new_fade();
        for _ in 0..2 {
            fade.advance(true, 0.0);
        }
        fade.advance(true, 0.5);
        assert_close(fade.opacity(), 0.5);
        fade.advance(false, 0.1);
        assert_close(fade.opacity(), 0.3);
        fade.advance(true, 0.1);
        assert_close(fade.opacity(), 0.4);
    }

    #[test]
    fn settling_jumps_to_the_target_with_no_hold_or_ramp() {
        let mut fade = new_fade();
        fade.advance(true, 0.1);
        fade.settle(true);
        assert_close(fade.opacity(), 1.0);
        fade.advance(false, 0.0);
        assert_close(fade.opacity(), 1.0);
        fade.settle(false);
        assert_close(fade.opacity(), 0.0);
        assert!(fade.is_gone());
        fade.advance(false, 1.0);
        assert_close(fade.opacity(), 0.0);
    }

    #[test]
    fn a_settled_fade_holds_again_for_the_next_change() {
        let mut fade = settled_shown();
        for _ in 0..4 {
            fade.advance(false, 5.0);
        }
        assert!(fade.is_gone());
        fade.advance(true, 5.0);
        fade.advance(true, 5.0);
        assert_close(fade.opacity(), 0.0);
        assert!(!fade.is_gone());
    }
}
