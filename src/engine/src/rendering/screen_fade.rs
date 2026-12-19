//! The one full-screen fade scripts drive with `Game.FadeOutGame`: a flat colour over the picture
//! whose cover runs from a delay through a linear ramp, and stays or clears at the end.
//!
//! The rules below were measured on the original in the capture `20261218-2206-qp_fade`.

use crate::papyrus::{FadeColour, ScreenFadeRequest};
use crate::utils::warn_once;

/// A fade-in asked of a clear screen cuts to full cover at once (+0.3 s in the capture), holds
/// through the delay and then rises linearly. Confirmed by `20261218-2206-qp_fade`.
pub const FADE_IN_FROM_CLEAR_STARTS_COVERED: bool = true;

/// How long a fade-out that does not stay faded holds its full cover before the picture cuts
/// back, a cut and no ramp: 0.1 to 0.2 s in `20261218-2206-qp_fade`.
pub const FULL_COVER_HOLD_WITHOUT_STAY_SECONDS: f32 = 0.15;

/// How much of the picture the fade hides, and in which colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cover {
    pub colour: FadeColour,
    /// Opacity of the colour, above 0 and at most 1.
    pub alpha: f32,
    /// How long the cover has been up without a break.
    pub seconds: f64,
}

impl Cover {
    /// The opacity the HUD is drawn with under this cover. The fade lies under the HUD. A black
    /// fade takes the HUD's own opacity down with it, linearly, to nothing at full cover; a
    /// white fade leaves the HUD as it is. Measured in `20261218-2206-qp_fade`: the compass at
    /// 61 % at about 50 % cover, gone at full black, at full brightness over full white. The
    /// capture cannot tell whether the original ties the HUD to the fade or switches to a
    /// loading-style state; both give these pixels.
    pub fn hud_opacity(&self) -> f32 {
        match self.colour {
            FadeColour::Black => 1.0 - self.alpha,
            FadeColour::White => 1.0,
        }
    }

    /// The opacity of the busy glyph that comes with a black cover: it rises with the cover and
    /// stays at full black, and white fades show none (`20261218-2206-qp_fade`).
    pub fn busy_glyph_opacity(&self) -> f32 {
        match self.colour {
            FadeColour::Black => self.alpha,
            FadeColour::White => 0.0,
        }
    }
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
    colour: FadeColour,
    alpha: f32,
    ramp: Option<Ramp>,
    /// Time left of the hold at full cover before the picture cuts back.
    release_in: Option<f32>,
    covered_seconds: f64,
}

impl Default for ScreenFade {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenFade {
    pub fn new() -> Self {
        Self {
            colour: FadeColour::Black,
            alpha: 0.0,
            ramp: None,
            release_in: None,
            covered_seconds: 0.0,
        }
    }

    /// Starts a fade. A fade already running ends where it stands and the new one goes on from
    /// that cover, with its own delay.
    pub fn request(&mut self, request: ScreenFadeRequest) {
        let clear = self.ramp.is_none() && self.alpha == 0.0;
        if clear && !request.fading_out && FADE_IN_FROM_CLEAR_STARTS_COVERED {
            self.alpha = 1.0;
        }
        if request.fading_out && !request.stay_faded {
            warn_once("fade-out-without-stay", || {
                "FadeOutGame fades out without staying faded: the picture cuts back after a short hold at full cover".to_owned()
            });
        }
        self.colour = request.colour;
        self.release_in = None;
        self.ramp = Some(Ramp {
            delay_left: request.delay_seconds.max(0.0),
            elapsed: 0.0,
            duration: request.duration_seconds.max(0.0),
            from: self.alpha,
            to: if request.fading_out { 1.0 } else { 0.0 },
            stay_faded: request.stay_faded,
        });
    }

    /// Moves the fade `dt` seconds on. ASSUMED: `dt` is world time, so the fade stands still
    /// while the Pip-Boy holds the world. A capture that decides it: a fade started with a long
    /// delay and the Pip-Boy opened during the delay, to see whether the fade runs on meanwhile.
    pub fn advance(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        if self.alpha > 0.0 {
            self.covered_seconds += f64::from(dt);
        } else {
            self.covered_seconds = 0.0;
        }
        self.advance_hold(dt);
        self.advance_ramp(dt);
    }

    fn advance_hold(&mut self, dt: f32) {
        let Some(left) = &mut self.release_in else {
            return;
        };
        *left -= dt;
        if *left <= 0.0 {
            self.release_in = None;
            self.alpha = 0.0;
            self.covered_seconds = 0.0;
        }
    }

    fn advance_ramp(&mut self, dt: f32) {
        let Some(ramp) = &mut self.ramp else {
            return;
        };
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
            self.alpha = ramp.to;
            if ramp.to > 0.0 && !ramp.stay_faded {
                self.release_in = Some(FULL_COVER_HOLD_WITHOUT_STAY_SECONDS);
            }
            self.ramp = None;
        }
    }

    /// What the fade hides now; `None` when the picture shows whole.
    pub fn cover(&self) -> Option<Cover> {
        (self.alpha > 0.0).then_some(Cover {
            colour: self.colour,
            alpha: self.alpha,
            seconds: self.covered_seconds,
        })
    }

    /// The opacity the HUD is drawn with now.
    pub fn hud_opacity(&self) -> f32 {
        self.cover().map_or(1.0, |cover| cover.hud_opacity())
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

    fn painted(fade: &ScreenFade) -> Option<(FadeColour, f32)> {
        fade.cover().map(|cover| (cover.colour, cover.alpha))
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
        assert_eq!(painted(&screen), Some((FadeColour::Black, 1.0)));
        run(&mut screen, 10.0);
        assert_eq!(alpha(&screen), 1.0, "a stayed fade holds");
    }

    #[test]
    fn a_fade_out_that_does_not_stay_holds_full_cover_briefly_and_then_cuts_back() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.0, 1.0, false));

        run(&mut screen, 0.75);
        assert_eq!(alpha(&screen), 0.75);
        run(&mut screen, 0.25);
        assert_eq!(alpha(&screen), 1.0, "full cover is reached, not skipped");
        screen.advance(FULL_COVER_HOLD_WITHOUT_STAY_SECONDS * 0.5);
        assert_eq!(alpha(&screen), 1.0, "and held");
        screen.advance(FULL_COVER_HOLD_WITHOUT_STAY_SECONDS * 0.6);
        assert!(!screen.covers_world(), "the cut is at once, not a ramp");
    }

    #[test]
    fn a_new_request_during_the_hold_at_full_cover_ends_the_cut_back() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.0, 0.0, false));
        screen.advance(0.0);

        screen.request(fade(true, FadeColour::Black, 0.0, 0.0, true));
        run(&mut screen, 1.0);

        assert_eq!(alpha(&screen), 1.0);
    }

    /// A known difference, not a fix: the original's behaviour here was not measured. The colour
    /// belongs to the fade that was asked last, so it changes at once, with the cover held.
    #[test]
    fn a_black_fade_in_after_a_held_white_cover_flips_to_black_at_once_known_difference() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::White, 0.0, 0.0, true));
        run(&mut screen, 1.0);
        assert_eq!(painted(&screen), Some((FadeColour::White, 1.0)));

        screen.request(fade(false, FadeColour::Black, 2.0, 1.0, false));

        assert_eq!(painted(&screen), Some((FadeColour::Black, 1.0)));
    }

    #[test]
    fn a_fade_in_asked_during_the_delay_of_a_fade_out_does_not_cut_to_cover() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 5.0, 1.0, true));
        run(&mut screen, 1.0);

        screen.request(fade(false, FadeColour::Black, 0.0, 1.0, false));

        assert_eq!(alpha(&screen), 0.0);
    }

    #[test]
    fn a_new_fade_out_with_a_delay_during_the_hold_keeps_the_cover_through_its_delay() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.0, 0.0, false));
        screen.advance(0.0);

        screen.request(fade(true, FadeColour::Black, 1.0, 0.0, true));
        run(&mut screen, 0.5);

        assert_eq!(alpha(&screen), 1.0);
    }
    #[test]
    fn a_black_cover_takes_the_hud_down_with_it_and_a_white_one_leaves_it() {
        let mut screen = ScreenFade::default();
        assert_eq!(screen.hud_opacity(), 1.0);
        screen.request(fade(true, FadeColour::Black, 0.0, 1.0, true));
        run(&mut screen, 0.5);
        assert_eq!(screen.hud_opacity(), 0.5);
        run(&mut screen, 0.5);
        assert_eq!(screen.hud_opacity(), 0.0);

        screen.request(fade(true, FadeColour::White, 0.0, 1.0, true));
        run(&mut screen, 1.0);
        assert_eq!(painted(&screen), Some((FadeColour::White, 1.0)));
        assert_eq!(screen.hud_opacity(), 1.0);
    }

    #[test]
    fn the_busy_glyph_rises_with_a_black_cover_only() {
        let black = Cover {
            colour: FadeColour::Black,
            alpha: 0.4,
            seconds: 1.0,
        };
        let white = Cover {
            colour: FadeColour::White,
            ..black
        };

        assert_eq!(black.busy_glyph_opacity(), 0.4);
        assert_eq!(white.busy_glyph_opacity(), 0.0);
    }

    #[test]
    fn the_cover_counts_the_time_it_has_been_up_and_starts_over_after_it_cleared() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::Black, 0.0, 0.0, true));
        run(&mut screen, 1.0);
        assert_eq!(screen.cover().unwrap().seconds, 0.75);

        screen.request(fade(false, FadeColour::Black, 0.0, 0.0, false));
        run(&mut screen, 0.5);
        screen.request(fade(true, FadeColour::Black, 0.0, 0.0, true));
        run(&mut screen, 0.25);

        assert_eq!(screen.cover().unwrap().seconds, 0.0);
    }

    #[test]
    fn a_fade_to_white_covers_in_white() {
        let mut screen = ScreenFade::default();
        screen.request(fade(true, FadeColour::White, 0.0, 10.0, true));

        run(&mut screen, 5.0);

        assert_eq!(painted(&screen), Some((FadeColour::White, 0.5)));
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
    fn a_fade_in_on_a_clear_screen_starts_from_full_cover() {
        let mut screen = ScreenFade::default();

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
    fn a_fade_in_during_a_fade_out_goes_back_from_where_the_cover_stands() {
        let mut screen = ScreenFade::default();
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

        assert_eq!(painted(&screen), Some((FadeColour::White, 1.0)));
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
