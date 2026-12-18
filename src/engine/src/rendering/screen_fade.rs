//! The one full-screen fade scripts drive with `Game.FadeOutGame`: a flat colour over the picture
//! whose cover runs from a delay through a linear ramp, and stays or clears at the end.

use crate::papyrus::{FadeColour, ScreenFadeRequest};
use crate::utils::warn_once;

/// ASSUMED (vanilla capture `qp_fade` pending): a fade-in asked of a clear screen starts at full
/// cover, so the picture cuts to the colour, holds through the delay and then rises. The quest
/// that leaves Vault 111 fades in at the moment the loading black hides the cut; false would make
/// such a call do nothing visible.
pub const FADE_IN_ON_CLEAR_SCREEN_STARTS_FROM_FULL_COVER: bool = true;

/// ASSUMED (vanilla capture `qp_fade` pending): the fade is drawn over the HUD as well as the
/// world; false draws it between the world and the HUD.
pub const FADE_DRAWS_OVER_HUD: bool = true;

/// How much of the picture the fade hides, and in which colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cover {
    pub colour: FadeColour,
    /// Opacity of the colour, above 0 and at most 1.
    pub alpha: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Ramp {
    delay_left: f32,
    elapsed: f32,
    duration: f32,
    from: f32,
    to: f32,
    stay_faded: bool,
}

#[derive(Debug)]
pub struct ScreenFade {
    from_full_cover_on_clear: bool,
    colour: FadeColour,
    alpha: f32,
    ramp: Option<Ramp>,
}

impl Default for ScreenFade {
    fn default() -> Self {
        Self::new(FADE_IN_ON_CLEAR_SCREEN_STARTS_FROM_FULL_COVER)
    }
}

impl ScreenFade {
    pub fn new(from_full_cover_on_clear: bool) -> Self {
        Self {
            from_full_cover_on_clear,
            colour: FadeColour::Black,
            alpha: 0.0,
            ramp: None,
        }
    }

    /// Starts a fade. A fade already running ends where it stands and the new one goes on from
    /// that cover, with its own delay.
    pub fn request(&mut self, request: ScreenFadeRequest) {
        let clear = self.ramp.is_none() && self.alpha == 0.0;
        if clear && !request.fading_out && self.from_full_cover_on_clear {
            self.alpha = 1.0;
        }
        if request.fading_out && !request.stay_faded {
            warn_once("fade-out-without-stay", || {
                "FadeOutGame fades out without staying faded: the cover is taken to clear again when the fade ends (ASSUMED)".to_owned()
            });
        }
        self.colour = request.colour;
        self.ramp = Some(Ramp {
            delay_left: request.delay_seconds.max(0.0),
            elapsed: 0.0,
            duration: request.duration_seconds.max(0.0),
            from: self.alpha,
            to: if request.fading_out { 1.0 } else { 0.0 },
            stay_faded: request.stay_faded,
        });
    }

    /// Moves the fade `dt` seconds on.
    pub fn advance(&mut self, dt: f32) {
        let Some(ramp) = &mut self.ramp else {
            return;
        };
        let dt = dt.max(0.0);
        let after_delay = (dt - ramp.delay_left).max(0.0);
        ramp.delay_left = (ramp.delay_left - dt).max(0.0);
        if ramp.delay_left > 0.0 {
            return;
        }
        ramp.elapsed += after_delay;
        let progress = if ramp.duration > 0.0 {
            (ramp.elapsed / ramp.duration).min(1.0)
        } else {
            1.0
        };
        self.alpha = ramp.from + (ramp.to - ramp.from) * progress;
        if progress >= 1.0 {
            let holds = ramp.to > 0.0 && ramp.stay_faded;
            self.alpha = if holds { 1.0 } else { 0.0 };
            self.ramp = None;
        }
    }

    /// What the fade hides now; `None` when the picture shows whole.
    pub fn cover(&self) -> Option<Cover> {
        (self.alpha > 0.0).then_some(Cover {
            colour: self.colour,
            alpha: self.alpha,
        })
    }

    pub fn covers_world(&self) -> bool {
        self.alpha > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 0.25;

    fn fade(
        fading_out: bool,
        colour: FadeColour,
        delay_seconds: f32,
        duration_seconds: f32,
        stay_faded: bool,
    ) -> ScreenFadeRequest {
        ScreenFadeRequest {
            fading_out,
            colour,
            delay_seconds,
            duration_seconds,
            stay_faded,
        }
    }

    fn alpha(fade: &ScreenFade) -> f32 {
        fade.cover().map_or(0.0, |cover| cover.alpha)
    }

    fn run(fade: &mut ScreenFade, seconds: f32) {
        let steps = (seconds / STEP).round() as u32;
        for _ in 0..steps {
            fade.advance(STEP);
        }
    }

    #[test]
    fn a_clear_screen_shows_no_cover() {
        let fade = ScreenFade::default();

        assert_eq!(fade.cover(), None);
        assert!(!fade.covers_world());
    }

    #[test]
    fn a_fade_out_waits_its_delay_ramps_linearly_and_holds_when_it_stays() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.5, 1.0, true));

        run(&mut screen, 0.5);
        assert_eq!(alpha(&screen), 0.0, "still in the delay");
        run(&mut screen, 0.5);
        assert_eq!(alpha(&screen), 0.5);
        run(&mut screen, 0.5);
        assert_eq!(
            screen.cover(),
            Some(Cover {
                colour: FadeColour::Black,
                alpha: 1.0
            })
        );
        run(&mut screen, 10.0);
        assert_eq!(alpha(&screen), 1.0, "a stayed fade holds");
    }

    #[test]
    fn a_fade_out_that_does_not_stay_clears_when_it_ends() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.0, 1.0, false));

        run(&mut screen, 0.75);
        assert_eq!(alpha(&screen), 0.75);
        run(&mut screen, 0.25);
        assert!(!screen.covers_world());
    }

    #[test]
    fn a_fade_to_white_covers_in_white() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::White, 0.0, 10.0, true));

        run(&mut screen, 5.0);

        assert_eq!(
            screen.cover(),
            Some(Cover {
                colour: FadeColour::White,
                alpha: 0.5
            })
        );
    }

    #[test]
    fn a_fade_out_then_a_fade_in_returns_to_the_picture_from_full_cover() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.0, 0.5, true));
        run(&mut screen, 1.0);
        screen.request(fade(false, FadeColour::Black, 0.5, 1.0, false));

        run(&mut screen, 0.5);
        assert_eq!(alpha(&screen), 1.0, "the delay holds the cover");
        run(&mut screen, 0.5);
        assert_eq!(alpha(&screen), 0.5);
        run(&mut screen, 0.5);
        assert!(!screen.covers_world());
    }

    #[test]
    fn a_fade_in_on_a_clear_screen_starts_from_full_cover_when_the_switch_says_so() {
        let mut screen = ScreenFade::new(true);

        screen.request(fade(false, FadeColour::Black, 2.0, 0.5, false));

        assert_eq!(alpha(&screen), 1.0, "the cut to the colour is at once");
        run(&mut screen, 2.0);
        assert_eq!(alpha(&screen), 1.0, "and holds through the delay");
        run(&mut screen, 0.25);
        assert_eq!(alpha(&screen), 0.5);
        run(&mut screen, 0.25);
        assert!(!screen.covers_world());
    }

    #[test]
    fn a_fade_in_on_a_clear_screen_does_nothing_visible_when_the_switch_says_so() {
        let mut screen = ScreenFade::new(false);

        screen.request(fade(false, FadeColour::Black, 2.0, 0.5, false));
        run(&mut screen, 3.0);

        assert!(!screen.covers_world());
    }

    #[test]
    fn a_fade_in_during_a_fade_out_goes_back_from_where_the_cover_stands() {
        let mut screen = ScreenFade::new(true);
        screen.request(fade(true, FadeColour::Black, 0.0, 1.0, true));
        run(&mut screen, 0.5);

        screen.request(fade(false, FadeColour::Black, 0.0, 1.0, false));
        assert_eq!(alpha(&screen), 0.5, "no jump to full cover mid-fade");
        run(&mut screen, 0.5);
        assert_eq!(alpha(&screen), 0.25);
        run(&mut screen, 0.5);
        assert!(!screen.covers_world());
    }

    #[test]
    fn a_new_fade_out_replaces_the_one_in_its_delay() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 5.0, 1.0, true));
        run(&mut screen, 1.0);

        screen.request(fade(true, FadeColour::White, 0.0, 1.0, true));
        run(&mut screen, 1.0);

        assert_eq!(
            screen.cover(),
            Some(Cover {
                colour: FadeColour::White,
                alpha: 1.0
            })
        );
        run(&mut screen, 10.0);
        assert_eq!(alpha(&screen), 1.0, "the replaced fade never fires");
    }

    #[test]
    fn a_fade_without_a_duration_jumps_at_the_end_of_its_delay() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.5, 0.0, true));

        run(&mut screen, 0.25);
        assert_eq!(alpha(&screen), 0.0);
        run(&mut screen, 0.25);
        assert_eq!(alpha(&screen), 1.0);
    }

    #[test]
    fn the_time_left_over_after_the_delay_counts_towards_the_ramp() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.1, 1.0, true));

        screen.advance(0.6);

        assert!((alpha(&screen) - 0.5).abs() < 1e-5, "{}", alpha(&screen));
    }

    #[test]
    fn a_frame_of_no_time_moves_nothing_and_a_negative_one_does_not_run_backwards() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.0, 1.0, true));
        screen.advance(0.5);

        screen.advance(0.0);
        screen.advance(-1.0);

        assert_eq!(alpha(&screen), 0.5);
    }
}
