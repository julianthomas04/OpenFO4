//! The opacity of a widget that fades in and out as a whole: a delay after its target changes,
//! then a linear ramp, each with its own length per direction.

/// How one direction of a fade runs, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FadeTiming {
    /// The time before the ramp starts, after the target changed from a settled state.
    pub delay: f32,
    /// How long a ramp over the whole range from 0 to 1 (or 1 to 0) takes.
    pub ramp: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Fade {
    show: FadeTiming,
    hide: FadeTiming,
    opacity: f32,
    shown: bool,
    delay_left: f32,
}

impl Fade {
    /// A fade that starts hidden.
    pub fn new(show: FadeTiming, hide: FadeTiming) -> Self {
        Self {
            show,
            hide,
            opacity: 0.0,
            shown: false,
            delay_left: 0.0,
        }
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Whether the widget has faded out and wants to be shown no more.
    pub fn is_gone(&self) -> bool {
        !self.shown && self.opacity <= 0.0
    }

    /// Puts the fade at the settled opacity of `shown`, with no delay and no ramp.
    pub fn settle(&mut self, shown: bool) {
        self.shown = shown;
        self.opacity = if shown { 1.0 } else { 0.0 };
        self.delay_left = 0.0;
    }

    /// Advances by `dt` seconds towards `shown`. A change of target from a settled state waits
    /// the new direction's delay; a change while the opacity has not settled (a delay or a ramp
    /// in progress) ramps back from the current opacity at once.
    pub fn advance(&mut self, shown: bool, dt: f32) {
        if shown != self.shown {
            let settled = if self.shown {
                self.opacity >= 1.0
            } else {
                self.opacity <= 0.0
            };
            self.shown = shown;
            self.delay_left = if settled { self.timing().delay } else { 0.0 };
        }
        let waited = dt.min(self.delay_left);
        self.delay_left -= waited;
        let step = (dt - waited) / self.timing().ramp;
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
        delay: 0.2,
        ramp: 1.0,
    };
    const HIDE: FadeTiming = FadeTiming {
        delay: 0.1,
        ramp: 0.5,
    };

    fn new_fade() -> Fade {
        Fade::new(SHOW, HIDE)
    }

    #[test]
    fn showing_waits_the_delay_then_rises_linearly_to_full() {
        for (shown_for, expected) in [
            (0.1, 0.0),
            (0.2, 0.0),
            (0.45, 0.25),
            (0.7, 0.5),
            (1.2, 1.0),
            (2.0, 1.0),
        ] {
            let mut fade = new_fade();
            fade.advance(true, shown_for);
            assert_close(fade.opacity(), expected);
        }
    }

    #[test]
    fn many_small_steps_match_one_large_step() {
        let mut stepped = new_fade();
        for _ in 0..70 {
            stepped.advance(true, 0.01);
        }
        let mut once = new_fade();
        once.advance(true, 0.7);
        assert_close(stepped.opacity(), once.opacity());
    }

    #[test]
    fn hiding_holds_full_for_the_delay_then_falls_linearly_to_zero() {
        for (hidden_for, expected) in [
            (0.05, 1.0),
            (0.1, 1.0),
            (0.2, 0.8),
            (0.35, 0.5),
            (0.6, 0.0),
            (1.0, 0.0),
        ] {
            let mut fade = new_fade();
            fade.advance(true, 5.0);
            fade.advance(false, hidden_for);
            assert_close(fade.opacity(), expected);
        }
    }

    #[test]
    fn leaving_during_a_hide_delay_or_a_show_delay_changes_nothing_and_waits_no_more() {
        let mut fade = new_fade();
        fade.advance(true, 5.0);
        fade.advance(false, 0.05);
        fade.advance(true, 0.0);
        assert_close(fade.opacity(), 1.0);
        let mut fade = new_fade();
        fade.advance(true, 0.1);
        fade.advance(false, 0.0);
        assert_close(fade.opacity(), 0.0);
        assert!(fade.is_gone());
    }

    #[test]
    fn a_reversal_mid_ramp_turns_from_the_current_opacity_with_no_new_delay() {
        let mut fade = new_fade();
        fade.advance(true, 0.7);
        assert_close(fade.opacity(), 0.5);
        fade.advance(false, 0.1);
        assert_close(fade.opacity(), 0.3);
        fade.advance(true, 0.1);
        assert_close(fade.opacity(), 0.4);
    }

    #[test]
    fn settling_jumps_to_the_target_with_no_delay_or_ramp() {
        let mut fade = new_fade();
        fade.advance(true, 0.1);
        fade.settle(true);
        assert_close(fade.opacity(), 1.0);
        fade.advance(false, 0.0);
        assert_close(fade.opacity(), 1.0);
        fade.settle(false);
        assert_close(fade.opacity(), 0.0);
        assert!(fade.is_gone());
    }

    #[test]
    fn a_settled_fade_waits_its_delay_again_for_the_next_change() {
        let mut fade = new_fade();
        fade.advance(true, 5.0);
        fade.advance(false, 5.0);
        assert!(fade.is_gone());
        fade.advance(true, 0.2);
        assert_close(fade.opacity(), 0.0);
        assert!(!fade.is_gone());
    }
}
