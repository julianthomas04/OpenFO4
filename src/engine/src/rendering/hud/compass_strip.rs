//! Where a direction lands on the compass strip. The original engine places every mark (letter,
//! location icon, quest marker) linearly in the angle off the view: `x = k * relative bearing`
//! from the marker holder's registration point, the same `k` for all of them. A letter shows only
//! inside the strip's half angle; a location icon slides under a clip at the outer edge of the
//! bar's end ticks ([`Strip::edge`]) instead.
//!
//! Measured in the vanilla capture job `20261214-0057-hud_compass_strip` (four kinds of marks,
//! rms residual 0.12 screen pixels at 1080p): `k = 3.020 +- 0.0015` stage pixels per degree, which
//! equals the centre of the bar's end tick (151 stage pixels from the bar's centre in the layout)
//! over [`HALF_ANGLE_DEG`]. `k` is derived from the layout here, the half angle is the named
//! default.

use super::clip::ClipRect;
use crate::bethesda_space::relative_bearing_degrees;
use crate::ui_layout::UiLayoutError;

/// The half angle of the strip in degrees: the original engine's own value, as no setting for it
/// was found (`fHUD_CompassDial` reads NOT FOUND with `getinisetting`). Provenance: the vanilla
/// capture job `20261214-0057-hud_compass_strip`, where the letters show at 45 degrees off the
/// view and are gone at exactly 50 on both sides, location icons show at 44 and are gone at 54,
/// and the quest marker pins to the bar end beyond 53.4. Uncertain: the cut lies between 45 and
/// 50 for the letters (and between 44 and 54 for the icons); 50 is taken because the measured `k`
/// equals the end tick's centre over 50 to within 0.0004 stage pixels per degree. A second case
/// (a run that changes the visible angle) is pending.
pub const HALF_ANGLE_DEG: f32 = 50.0;

/// How far a rectangle's right edge may be from the bar's right end and still reach it, in stage
/// pixels: the flattening rounds edges to the twentieth of a pixel the movie stores, so edges that
/// meet differ by float noise only, which a thousandth of a pixel covers by far.
const EDGE_TOLERANCE: f32 = 1e-3;

/// The compass's angle-to-position rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    px_per_degree: f32,
    edge: f32,
}

impl Strip {
    /// The rule for a bar drawn as `bar` (stage rectangles) around a marker holder at stage x
    /// `holder_x`: the end tick is the narrowest rectangle reaching the bar's right end.
    pub fn resolve(
        movie: &str,
        path: &str,
        holder_x: f32,
        bar: &[ClipRect],
    ) -> Result<Self, UiLayoutError> {
        let right = bar
            .iter()
            .map(|rect| rect.x + rect.w)
            .fold(f32::NEG_INFINITY, f32::max);
        let widest = bar.iter().map(|rect| rect.w).fold(0.0, f32::max);
        let tick = bar
            .iter()
            .filter(|rect| (rect.x + rect.w - right).abs() <= EDGE_TOLERANCE)
            .min_by(|a, b| a.w.total_cmp(&b.w))
            .filter(|tick| tick.w < widest);
        let Some(tick) = tick else {
            return Err(UiLayoutError::unresolved(
                movie,
                path,
                "the compass bar has no end tick at its right end",
            ));
        };
        let tick_centre = tick.x + tick.w / 2.0 - holder_x;
        if !(tick_centre.is_finite() && tick_centre > 0.0) {
            return Err(UiLayoutError::unresolved(
                movie,
                path,
                format!(
                    "the compass bar's end tick lies at {tick_centre}, not right of the marker holder"
                ),
            ));
        }
        Ok(Self {
            px_per_degree: tick_centre / HALF_ANGLE_DEG,
            edge: right - holder_x,
        })
    }

    /// How far the clip of the location icons lies from the marker holder on either side, in
    /// stage pixels: the outer edge of the bar's end ticks (the bar's right end from the holder;
    /// the left side is taken as its mirror image). Measured in the vanilla capture job
    /// `20261214-0603-hud_compass_b1080` at 1920x1080: icon ink stops at stage -152.0 from the
    /// compass centre (+-0.05); on the right no ink appears from 1190 on, which fits +152 (1188 and
    /// 1189 are covered by the quest marker's shadow, so the right edge itself is not read).
    pub fn edge(self) -> f32 {
        self.edge
    }

    /// The stage x offset from the marker holder of a mark `relative_deg` degrees off the view
    /// (positive to the right); `None` outside the half angle, where the mark is not drawn at all.
    pub fn offset(self, relative_deg: f32) -> Option<f32> {
        (relative_deg.abs() < HALF_ANGLE_DEG).then_some(relative_deg * self.px_per_degree)
    }

    /// [`Self::offset`] of a mark at compass `bearing` degrees for a view facing `heading`.
    pub fn offset_of_bearing(self, bearing: f32, heading: f32) -> Option<f32> {
        self.offset(relative_bearing_degrees(bearing, heading))
    }

    /// The offset of a mark at compass `bearing` degrees for a view facing `heading` by the linear
    /// rule at any angle, for marks that a clip ([`Self::edge`]) bounds instead of the half angle.
    pub fn offset_of_bearing_unbounded(self, bearing: f32, heading: f32) -> f32 {
        relative_bearing_degrees(bearing, heading) * self.px_per_degree
    }
}

#[cfg(test)]
impl Strip {
    /// A strip of `px_per_degree` stage pixels per degree, its clip one pixel beyond the end
    /// tick's centre, as the game's 2 pixel ticks lie.
    pub(super) fn with_scale(px_per_degree: f32) -> Self {
        Self::with_geometry(px_per_degree, px_per_degree * HALF_ANGLE_DEG + 1.0)
    }

    /// A strip of `px_per_degree` stage pixels per degree clipping at `edge` from the holder.
    pub(super) fn with_geometry(px_per_degree: f32, edge: f32) -> Self {
        Self {
            px_per_degree,
            edge,
        }
    }

    /// Stage pixels per degree off the view.
    pub(super) fn px_per_degree(self) -> f32 {
        self.px_per_degree
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, w: f32) -> ClipRect {
        ClipRect {
            x,
            y: 0.0,
            w,
            h: 2.0,
            colour: [1.0; 3],
            alpha: 1.0,
        }
    }

    /// A bar like the game's around a holder at x 640: ticks 2 wide at each end of a baseline
    /// reaching from 488 to 792.
    fn bar() -> Vec<ClipRect> {
        vec![rect(488.0, 2.0), rect(790.0, 2.0), rect(488.0, 304.0)]
    }

    #[test]
    fn the_scale_is_the_end_tick_centre_over_the_half_angle() {
        let strip = Strip::resolve("M", "bar", 640.0, &bar()).unwrap();
        assert!((strip.px_per_degree() - 151.0 / HALF_ANGLE_DEG).abs() < 1e-6);
        let wider = vec![rect(470.0, 4.0), rect(806.0, 4.0), rect(470.0, 340.0)];
        let strip = Strip::resolve("M", "bar", 640.0, &wider).unwrap();
        assert!((strip.px_per_degree() - 168.0 / HALF_ANGLE_DEG).abs() < 1e-6);
    }

    /// Vanilla capture job `20261214-0057-hud_compass_strip`: `k = 3.020 +- 0.0015` stage pixels
    /// per degree for the bar whose end tick centre is 151 stage pixels from the holder.
    #[test]
    fn the_scale_of_the_game_bar_is_the_vanilla_scale() {
        let strip = Strip::resolve("M", "bar", 640.0, &bar()).unwrap();
        assert!((strip.px_per_degree() - 3.020).abs() <= 0.0015);
    }

    /// Same job: the letters show at 45 degrees off the view and are gone at 50.
    #[test]
    fn a_mark_shows_at_45_degrees_and_is_gone_at_50_as_in_vanilla() {
        let strip = Strip::with_scale(3.0);
        for side in [1.0, -1.0] {
            assert!(strip.offset(side * 45.0).is_some(), "{side}");
            assert_eq!(strip.offset(side * 50.0), None, "{side}");
        }
    }

    #[test]
    fn the_clip_edge_is_the_outer_edge_of_the_bar_from_the_holder() {
        let strip = Strip::resolve("M", "bar", 640.0, &bar()).unwrap();
        assert_eq!(strip.edge(), 152.0);
        let wider = vec![rect(470.0, 4.0), rect(806.0, 4.0), rect(470.0, 340.0)];
        assert_eq!(
            Strip::resolve("M", "bar", 640.0, &wider).unwrap().edge(),
            170.0
        );
    }

    #[test]
    fn the_unbounded_offset_follows_the_linear_rule_past_the_half_angle() {
        let strip = Strip::with_scale(3.0);
        let past = HALF_ANGLE_DEG + 3.0;
        assert_eq!(strip.offset_of_bearing_unbounded(past, 0.0), past * 3.0);
        assert_eq!(strip.offset_of_bearing_unbounded(350.0, 0.0), -30.0);
        assert_eq!(strip.offset_of_bearing(past, 0.0), None);
    }

    #[test]
    fn a_bar_without_an_end_tick_is_refused() {
        let error = Strip::resolve("M", "bar", 640.0, &[rect(490.0, 300.0)]).unwrap_err();
        assert!(error.to_string().contains("end tick"), "{error}");
        let error = Strip::resolve("M", "bar", 640.0, &[]).unwrap_err();
        assert!(error.to_string().contains("end tick"), "{error}");
    }

    #[test]
    fn an_end_tick_left_of_the_holder_is_refused() {
        let error = Strip::resolve("M", "bar", 900.0, &bar()).unwrap_err();
        assert!(error.to_string().contains("not right of"), "{error}");
    }

    #[test]
    fn a_mark_is_placed_linearly_in_its_angle_off_the_view() {
        let strip = Strip::with_scale(3.0);
        assert_eq!(strip.offset(0.0), Some(0.0));
        assert_eq!(strip.offset(10.0), Some(30.0));
        assert_eq!(strip.offset(-20.0), Some(-60.0));
    }

    #[test]
    fn a_mark_shows_only_strictly_inside_the_half_angle() {
        let strip = Strip::with_scale(3.0);
        let inside = HALF_ANGLE_DEG - 0.1;
        assert!(strip.offset(inside).is_some());
        assert!(strip.offset(-inside).is_some());
        for outside in [HALF_ANGLE_DEG, HALF_ANGLE_DEG + 0.1, 180.0] {
            assert_eq!(strip.offset(outside), None, "{outside}");
            assert_eq!(strip.offset(-outside), None, "{outside}");
        }
    }
}
