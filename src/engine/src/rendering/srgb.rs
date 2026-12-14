//! The sRGB transfer function: stored and displayed colour values against linear light, for
//! everything that converts between them (lighting, the interface colours, the HUD).

/// One 8-bit sRGB channel as linear light.
pub(crate) fn srgb_to_linear(channel: u8) -> f32 {
    srgb_unit_to_linear(f32::from(channel) / 255.0)
}

/// One sRGB channel stored as 0 to 1, as linear light.
pub(crate) fn srgb_unit_to_linear(encoded: f32) -> f32 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// One channel of linear light as its sRGB value, 0 to 1 for 0 to 1.
pub(crate) fn linear_to_srgb_unit(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(2.4_f32.recip()) - 0.055
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "zero converts exactly")]
mod tests {
    use super::*;

    #[test]
    fn srgb_endpoints_map_to_zero_and_one() {
        assert_eq!(srgb_to_linear(0), 0.0);
        assert!((srgb_to_linear(255) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn srgb_uses_the_linear_segment_below_the_threshold_and_the_power_curve_above() {
        // 10/255 = 0.0392 is below 0.04045: encoded / 12.92.
        assert!((srgb_to_linear(10) - 0.003_035).abs() < 1e-5);
        // Mid grey 128 is 0.2158605 in linear light (standard sRGB table value).
        assert!((srgb_to_linear(128) - 0.215_860).abs() < 1e-4);
    }

    #[test]
    fn encoding_undoes_decoding_on_both_segments() {
        for byte in [0_u8, 5, 10, 11, 128, 254, 255] {
            let encoded = linear_to_srgb_unit(srgb_to_linear(byte)) * 255.0;
            assert!(
                (encoded - f32::from(byte)).abs() < 1e-3,
                "{byte}: {encoded}"
            );
        }
    }
}
