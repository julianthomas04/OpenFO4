//! The loss of level a sound has with its distance from the listener, from the `ATTN` record of
//! its output model.

use crate::assets::db::sound_catalog::AttenuationData;

/// The points of the fade-out curve: full level at the start distance, then the four values of the
/// record, spread evenly over the distances up to the end distance.
const CURVE_POINTS: usize = 5;
const PERCENT: f32 = 100.0;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DistanceGainError {
    #[error(
        "the fade-in distances {start} to {end} of the attenuation are not empty, and how the \
         fade-in curve applies is not known"
    )]
    FadeInNotEmpty { start: f32, end: f32 },
    #[error("the fade-in ends at {end} before it starts at {start}")]
    FadeInBackwards { start: f32, end: f32 },
    #[error("the fade-out ends at {end} before it starts at {start}")]
    FadeOutBackwards { start: f32, end: f32 },
    #[error("the attenuation distances are not finite")]
    NotFinite,
}

/// How the amplitude of a sound falls with the distance, in game units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DistanceGain {
    start: f32,
    end: f32,
    points: [f32; CURVE_POINTS],
}

impl DistanceGain {
    pub fn from_attenuation(data: &AttenuationData) -> Result<Self, DistanceGainError> {
        let distances = [
            data.fade_in_start,
            data.fade_in_end,
            data.fade_out_start,
            data.fade_out_end,
        ];
        if distances.iter().any(|distance| !distance.is_finite()) {
            return Err(DistanceGainError::NotFinite);
        }
        if data.fade_in_end < data.fade_in_start {
            return Err(DistanceGainError::FadeInBackwards {
                start: data.fade_in_start,
                end: data.fade_in_end,
            });
        }
        if data.fade_in_end > data.fade_in_start {
            return Err(DistanceGainError::FadeInNotEmpty {
                start: data.fade_in_start,
                end: data.fade_in_end,
            });
        }
        if data.fade_out_end < data.fade_out_start {
            return Err(DistanceGainError::FadeOutBackwards {
                start: data.fade_out_start,
                end: data.fade_out_end,
            });
        }
        let mut points = [1.0; CURVE_POINTS];
        for (point, percent) in points[1..].iter_mut().zip(data.fade_out_curve) {
            *point = f32::from(percent) / PERCENT;
        }
        Ok(Self {
            start: data.fade_out_start,
            end: data.fade_out_end,
            points,
        })
    }

    /// The amplitude, 0 to 1 for a record that only falls, of a sound `distance` game units from
    /// the listener: 1 up to the start distance, then linear in amplitude between the points of the
    /// curve, which sit at equal steps of distance from the start to the end, and the last point
    /// beyond it. A distance that is not a number counts as beyond the end.
    ///
    /// MEASURED only up to about 910 units: in the vanilla klaxon capture (`SOMStereoRad04000_verb`,
    /// start 150, end 4000, curve 50, 20, 5, 0) this fits the levels at 265, 491 and 910 units to
    /// within 0.2 dB (`script-audio_score-klaxon.md`, "A"); farther out it is unverified.
    pub fn amplitude(&self, distance: f32) -> f32 {
        if distance.is_nan() {
            return self.points[CURVE_POINTS - 1];
        }
        if distance <= self.start {
            return self.points[0];
        }
        if distance >= self.end {
            return self.points[CURVE_POINTS - 1];
        }
        let intervals = (CURVE_POINTS - 1) as f32;
        let position = (distance - self.start) / (self.end - self.start) * intervals;
        let index = (position as usize).min(CURVE_POINTS - 2);
        let fraction = position - index as f32;
        self.points[index] + (self.points[index + 1] - self.points[index]) * fraction
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::decibels::amplitude_to_db;

    fn klaxon() -> AttenuationData {
        AttenuationData {
            fade_in_start: 0.0,
            fade_in_end: 0.0,
            fade_out_start: 150.0,
            fade_out_end: 4000.0,
            fade_in_curve: [100; 4],
            fade_out_curve: [50, 20, 5, 0],
            attenuates_with_distance: true,
        }
    }

    fn gain() -> DistanceGain {
        DistanceGain::from_attenuation(&klaxon()).unwrap()
    }

    #[test]
    fn the_klaxon_levels_of_the_vanilla_capture_are_reproduced_within_two_tenths_of_a_decibel() {
        let at_nearest_window = amplitude_to_db(gain().amplitude(115.82));
        for (distance, measured_db) in [(264.62, -0.36), (491.29, -1.70), (909.89, -4.22)] {
            let relative = amplitude_to_db(gain().amplitude(distance)) - at_nearest_window;
            assert!(
                (relative - measured_db).abs() < 0.2,
                "{distance} units: {relative} dB against {measured_db} dB"
            );
        }
    }

    #[test]
    fn the_level_is_full_up_to_the_start_distance_and_meets_every_curve_point() {
        let gain = gain();
        let step = (4000.0 - 150.0) / 4.0;

        assert_eq!(gain.amplitude(0.0), 1.0);
        assert_eq!(gain.amplitude(150.0), 1.0);
        for (index, expected) in [0.5, 0.2, 0.05, 0.0].into_iter().enumerate() {
            let amplitude = gain.amplitude(150.0 + step * (index + 1) as f32);
            assert!((amplitude - expected).abs() < 1e-5, "{index}: {amplitude}");
        }
    }

    #[test]
    fn a_distance_one_step_below_the_end_stays_on_the_last_segment() {
        let end = 6127.2344_f32;
        let gain = DistanceGain::from_attenuation(&AttenuationData {
            fade_out_start: 1675.156_f32,
            fade_out_end: end,
            ..klaxon()
        })
        .unwrap();

        let amplitude = gain.amplitude(f32::from_bits(end.to_bits() - 1));

        assert!(amplitude.abs() < 1e-3, "{amplitude}");
    }

    #[test]
    fn between_two_points_the_amplitude_is_linear() {
        let step = (4000.0 - 150.0) / 4.0;

        let halfway = gain().amplitude(150.0 + step * 1.5);

        assert!((halfway - 0.35).abs() < 1e-5, "{halfway}");
    }

    #[test]
    fn beyond_the_end_the_last_point_holds() {
        let mut data = klaxon();
        data.fade_out_curve = [50, 20, 5, 10];
        let gain = DistanceGain::from_attenuation(&data).unwrap();

        assert_eq!(gain.amplitude(9000.0), 0.1);
        assert_eq!(gain.amplitude(f32::NAN), 0.1);
    }

    #[test]
    fn a_fade_out_without_a_span_steps_from_full_to_the_last_point() {
        let mut data = klaxon();
        data.fade_out_end = data.fade_out_start;

        let gain = DistanceGain::from_attenuation(&data).unwrap();

        assert_eq!(gain.amplitude(150.0), 1.0);
        assert_eq!(gain.amplitude(150.5), 0.0);
    }

    #[test]
    fn a_fade_in_that_is_not_empty_is_an_error() {
        let mut data = klaxon();
        data.fade_in_end = 50.0;

        let error = DistanceGain::from_attenuation(&data).unwrap_err();

        assert!(matches!(error, DistanceGainError::FadeInNotEmpty { .. }));
    }

    #[test]
    fn a_fade_in_that_ends_before_it_starts_is_an_error() {
        let mut data = klaxon();
        data.fade_in_start = 50.0;
        data.fade_in_end = 0.0;

        let error = DistanceGain::from_attenuation(&data).unwrap_err();

        assert!(matches!(error, DistanceGainError::FadeInBackwards { .. }));
    }

    #[test]
    fn a_fade_out_that_ends_before_it_starts_is_an_error() {
        let mut data = klaxon();
        data.fade_out_end = 100.0;

        let error = DistanceGain::from_attenuation(&data).unwrap_err();

        assert!(matches!(error, DistanceGainError::FadeOutBackwards { .. }));
    }

    #[test]
    fn distances_that_are_not_finite_are_an_error() {
        let mut data = klaxon();
        data.fade_out_end = f32::INFINITY;

        let error = DistanceGain::from_attenuation(&data).unwrap_err();

        assert_eq!(error, DistanceGainError::NotFinite);
    }
}
