//! The auto exposure pass on the GPU: which luminance statistic it meters, how the image space's
//! limits bound the exposure, and how the adapted luminance follows a brighter or darker picture.

use glam::UVec2;
use wgpu::util::DeviceExt;

use super::{AutoExposure, AutoExposureParams, STATE_BYTES};
use crate::rendering::{
    gpu_profiler::GpuProfiler,
    gpu_test::{extent, f32_to_f16_bits, map_read, test_device, through_f16},
    lighting::{sky_measured::SUN_DISC_BRIGHTNESS, state::ExposureReadout},
    post::{dof_test_support::view_of, hdr_target::HDR_FORMAT},
};

/// The size of the picture the tests meter unless they name another.
const SIZE: UVec2 = UVec2::new(64, 64);
/// The brightest luminance a half-float scene target holds.
const MAX_HALF: f32 = 65504.0;
const TARGET: f32 = 0.09;

fn params(min: f32, max: f32) -> AutoExposureParams {
    AutoExposureParams {
        adaptation: 1.0,
        darkening: 0.0,
        target_luminance: TARGET,
        min,
        max,
        ev_scale: 1.0,
        auto: 1,
    }
}

fn unclamped() -> AutoExposureParams {
    params(0.01, 100.0)
}

struct Meter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    exposure: AutoExposure,
    profiler: GpuProfiler,
}

impl Meter {
    fn new(test: &str) -> Option<Self> {
        let (device, queue) = test_device(test)?;
        let scene = Self::scene(&device, &queue, SIZE, |_, _| 1.0);
        let exposure = AutoExposure::new(&device, &view_of(&scene));
        let profiler = GpuProfiler::new(&device, &queue);
        Some(Self {
            device,
            queue,
            exposure,
            profiler,
        })
    }

    /// A grey picture of `size` whose texel at (x, y) has `luminance(x, y)`, which may be
    /// negative, infinite or NaN.
    fn scene(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: UVec2,
        luminance: impl Fn(u32, u32) -> f32,
    ) -> wgpu::Texture {
        let bytes: Vec<u8> = (0..size.y)
            .flat_map(|y| (0..size.x).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let grey = half_bits(luminance(x, y));
                [grey, grey, grey, half_bits(1.0)]
            })
            .flat_map(u16::to_le_bytes)
            .collect();
        device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("auto_exposure_test_scene"),
                size: extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &bytes,
        )
    }

    /// The state after metering one frame of a picture whose left half has `left` and right
    /// half `right` as grey luminance.
    fn frame(&mut self, left: f32, right: f32, params: &AutoExposureParams) -> ExposureReadout {
        self.picture(|x, _| if x < SIZE.x / 2 { left } else { right }, params)
    }

    fn picture(
        &mut self,
        luminance: impl Fn(u32, u32) -> f32,
        params: &AutoExposureParams,
    ) -> ExposureReadout {
        self.picture_of(SIZE, luminance, params)
    }

    fn picture_of(
        &mut self,
        size: UVec2,
        luminance: impl Fn(u32, u32) -> f32,
        params: &AutoExposureParams,
    ) -> ExposureReadout {
        let scene = Self::scene(&self.device, &self.queue, size, luminance);
        self.exposure.rebind_source(&self.device, &view_of(&scene));
        self.exposure.write_params(&self.queue, params);
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("auto_exposure_test_readback"),
            size: STATE_BYTES,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.exposure.encode(&mut encoder, &self.profiler);
        encoder.copy_buffer_to_buffer(&self.exposure.state, 0, &readback, 0, STATE_BYTES);
        self.queue.submit(std::iter::once(encoder.finish()));
        *bytemuck::from_bytes(&map_read(&self.device, &readback))
    }
}

fn half_bits(value: f32) -> u16 {
    if value.is_nan() {
        0x7e00
    } else if value.is_infinite() {
        if value > 0.0 { 0x7c00 } else { 0xfc00 }
    } else {
        f32_to_f16_bits(value)
    }
}

const RELATIVE_TOLERANCE: f32 = 1e-3;

fn assert_within(actual: f32, expected: f32, tolerance: f32, what: &str) {
    assert!(
        (actual / expected - 1.0).abs() < tolerance,
        "{what}: {actual}, expected {expected}"
    );
}

fn assert_near(actual: f32, expected: f32, what: &str) {
    assert_within(actual, expected, RELATIVE_TOLERANCE, what);
}

/// The mean luminance of a finite picture of `size` as the meter defines it, in double precision.
fn reference_mean(size: UVec2, luminance: impl Fn(u32, u32) -> f32) -> f32 {
    let total: f64 = (0..size.y)
        .flat_map(|y| (0..size.x).map(move |x| (x, y)))
        .map(|(x, y)| f64::from(through_f16(luminance(x, y))).clamp(1e-4, 1e6))
        .sum();
    (total / f64::from(size.x * size.y)) as f32
}

/// A texture-like pattern whose every region differs, in binary fractions a half float holds.
fn busy(x: u32, y: u32) -> f32 {
    0.0625 + ((x * 7 + y * 3) % 16) as f32 / 16.0
}

/// `busy`, with `bright` on the last column, the last row and the first texel.
fn with_bright_edges(size: UVec2, bright: f32) -> impl Fn(u32, u32) -> f32 {
    move |x, y| {
        if x == size.x - 1 || y == size.y - 1 || (x, y) == (0, 0) {
            bright
        } else {
            busy(x, y)
        }
    }
}

#[test]
fn the_meter_reads_the_mean_luminance_of_the_picture() {
    let Some(mut meter) = Meter::new("auto exposure mean") else {
        return;
    };
    let state = meter.frame(0.02, 1.0, &unclamped());
    assert_near(state.adapted_luminance, 0.51, "adapted luminance");
    assert_near(state.exposure, TARGET / 0.51, "exposure");
}

#[test]
fn the_exposure_stays_within_the_image_space_limits() {
    let Some(mut meter) = Meter::new("auto exposure limits") else {
        return;
    };
    assert_near(
        meter.frame(1.0, 1.0, &params(0.5, 6.0)).exposure,
        0.5,
        "bright picture",
    );
    assert_near(
        meter.frame(0.001, 0.001, &params(0.5, 6.0)).exposure,
        6.0,
        "dark picture",
    );
}

#[test]
fn towards_a_brighter_picture_the_adapted_luminance_blends_by_the_adaptation() {
    let Some(mut meter) = Meter::new("auto exposure brightening") else {
        return;
    };
    meter.frame(0.1, 0.1, &unclamped());
    let blended = meter.frame(
        0.5,
        0.5,
        &AutoExposureParams {
            adaptation: 0.25,
            darkening: 0.5,
            ..unclamped()
        },
    );
    assert_near(blended.adapted_luminance, 0.2, "adapted luminance");
}

#[test]
fn the_state_keeps_the_measured_luminance_apart_from_the_adapted_one() {
    let Some(mut meter) = Meter::new("auto exposure measured") else {
        return;
    };
    meter.frame(0.1, 0.1, &unclamped());
    let slow = AutoExposureParams {
        adaptation: 0.25,
        darkening: 0.5,
        ..unclamped()
    };

    let brighter = meter.frame(0.5, 0.5, &slow);
    assert_near(brighter.measured_luminance, 0.5, "brighter picture");
    assert_near(brighter.adapted_luminance, 0.2, "adapted luminance");

    let darker = meter.frame(0.02, 0.02, &slow);
    assert_near(darker.measured_luminance, 0.02, "darker picture");
}

#[test]
fn the_readout_reads_the_state_buffer_in_field_order() {
    let state = [0.25_f32, 2.0, 0.5];

    let readout: ExposureReadout = *bytemuck::from_bytes(bytemuck::bytes_of(&state));

    assert_eq!(
        (
            readout.adapted_luminance,
            readout.exposure,
            readout.measured_luminance
        ),
        (0.25, 2.0, 0.5)
    );
    assert_eq!(STATE_BYTES, std::mem::size_of_val(&state) as u64);
}

#[test]
fn towards_a_darker_picture_the_adapted_luminance_falls_by_the_darkening_share() {
    let Some(mut meter) = Meter::new("auto exposure darkening") else {
        return;
    };
    meter.frame(0.5, 0.5, &unclamped());
    let darkening = AutoExposureParams {
        adaptation: 0.0,
        darkening: 0.5,
        ..unclamped()
    };
    assert_near(
        meter.frame(0.1, 0.1, &darkening).adapted_luminance,
        0.25,
        "one frame",
    );
    assert_near(
        meter.frame(0.1, 0.1, &darkening).adapted_luminance,
        0.125,
        "two frames",
    );
    assert_near(
        meter.frame(0.1, 0.1, &darkening).adapted_luminance,
        0.1,
        "never below the metered",
    );
}

/// The brightest texel the engine draws: the centre of a white sun disc at the largest sky scale
/// of a vanilla weather image space (5). Whether the sky scale applies to the disc is not measured.
const HOT_TEXEL: f32 = SUN_DISC_BRIGHTNESS * 5.0;

#[test]
fn one_hot_texel_counts_fully_in_the_mean() {
    let Some(mut meter) = Meter::new("auto exposure hot texel") else {
        return;
    };
    let ground = 0.01;
    let state = meter.picture(
        |x, y| {
            if (x, y) == (SIZE.x / 2, SIZE.y / 2) {
                HOT_TEXEL
            } else {
                ground
            }
        },
        &unclamped(),
    );
    let samples = (SIZE.x * SIZE.y) as f32;
    let mean = ground + (HOT_TEXEL - ground) / samples;
    assert_near(state.adapted_luminance, mean, "adapted luminance");
    assert_near(state.exposure, TARGET / mean, "exposure");
    assert!(
        mean / ground - 1.0 > 10.0 * RELATIVE_TOLERANCE,
        "one of 4096 texels must move the mean measurably, not by {}",
        mean / ground
    );
}

fn assert_metered(meter: &mut Meter, size: UVec2, luminance: impl Fn(u32, u32) -> f32, what: &str) {
    let state = meter.picture_of(size, &luminance, &unclamped());
    assert_near(
        state.adapted_luminance,
        reference_mean(size, &luminance),
        what,
    );
}

#[test]
fn a_uniform_picture_meters_its_own_luminance() {
    let Some(mut meter) = Meter::new("auto exposure uniform") else {
        return;
    };
    let state = meter.picture_of(UVec2::new(1920, 1080), |_, _| 0.375, &unclamped());
    assert_within(state.adapted_luminance, 0.375, 1e-5, "adapted luminance");
}

#[test]
fn a_picture_smaller_than_a_tile_in_both_axes_meters_its_own_luminance() {
    let Some(mut meter) = Meter::new("auto exposure tiny") else {
        return;
    };
    for size in [UVec2::new(3, 2), UVec2::new(1, 1)] {
        let state = meter.picture_of(size, |_, _| 0.375, &unclamped());
        assert_within(
            state.adapted_luminance,
            0.375,
            1e-5,
            &format!("{size} adapted luminance"),
        );
    }
}

#[test]
fn a_small_bright_detail_does_not_step_the_mean_as_it_moves() {
    let Some(mut meter) = Meter::new("auto exposure moving detail") else {
        return;
    };
    let size = UVec2::new(320, 180);
    let background = 0.039_062_5;
    let spot = 20.0;
    let spot_texels = 9.0;
    let expected = background + spot_texels * (spot - background) / (size.x * size.y) as f32;
    let metered: Vec<f32> = (0..24)
        .map(|frame| {
            let state = meter.picture_of(
                size,
                |x, y| {
                    let inside =
                        |origin: u32, at: u32| at >= origin + frame && at < origin + frame + 3;
                    if inside(100, x) && inside(60, y) {
                        spot
                    } else {
                        background
                    }
                },
                &unclamped(),
            );
            state.adapted_luminance
        })
        .collect();
    let brightest = metered.iter().copied().fold(f32::MIN, f32::max);
    let darkest = metered.iter().copied().fold(f32::MAX, f32::min);
    assert!(
        brightest / darkest <= 1.0 + 1e-4,
        "the mean stepped from {darkest} to {brightest} while the detail moved"
    );
    assert_near(darkest, expected, "adapted luminance");
}

#[test]
fn every_pixel_counts_including_the_last_row_and_column() {
    let Some(mut meter) = Meter::new("auto exposure edges") else {
        return;
    };
    let size = UVec2::new(203, 117);
    assert_metered(
        &mut meter,
        size,
        with_bright_edges(size, 8.0),
        "bright edges",
    );
}

#[test]
fn a_picture_narrower_than_a_tile_is_metered_whole() {
    let Some(mut meter) = Meter::new("auto exposure narrow") else {
        return;
    };
    assert_metered(&mut meter, UVec2::new(20, 900), busy, "20x900");
}

#[test]
fn the_meter_follows_the_picture_through_resizes() {
    let Some(mut meter) = Meter::new("auto exposure resize") else {
        return;
    };
    for size in [
        UVec2::new(1920, 1080),
        UVec2::new(203, 117),
        UVec2::new(2560, 1440),
        UVec2::new(64, 64),
    ] {
        assert_metered(
            &mut meter,
            size,
            with_bright_edges(size, 8.0),
            &format!("{size}"),
        );
    }
}

#[test]
fn the_largest_picture_the_device_allows_is_metered_whole() {
    let Some(mut meter) = Meter::new("auto exposure largest picture") else {
        return;
    };
    let longest = meter.device.limits().max_texture_dimension_2d;
    for size in [UVec2::new(longest, 64), UVec2::new(64, longest)] {
        assert_metered(
            &mut meter,
            size,
            with_bright_edges(size, 1000.0),
            &format!("{size}"),
        );
    }
}

#[test]
fn every_texel_is_guarded_on_its_own() {
    let Some(mut meter) = Meter::new("auto exposure guard") else {
        return;
    };
    for (texel, counted) in [
        (f32::NAN, 1e-4),
        (f32::INFINITY, 1e-4),
        (f32::NEG_INFINITY, 1e-4),
        (-1.0, 1e-4),
        (0.0, 1e-4),
        (MAX_HALF, MAX_HALF),
    ] {
        let state = meter.frame(texel, 1.0, &unclamped());
        assert_near(
            state.adapted_luminance,
            f32::midpoint(counted, 1.0),
            &format!("half the picture {texel}"),
        );
    }
}
