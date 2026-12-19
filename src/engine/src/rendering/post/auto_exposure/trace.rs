//! The per-frame trace of the exposure meter, switched on by `OPENFO4_EXPOSURE_TRACE`.

use std::{cell::Cell, time::Instant};

use super::AutoExposureParams;
use crate::rendering::{
    lighting::state::{ExposureReadout, darkening_dt},
    readback_ring::SLOTS,
};

pub(super) const TRACE_ENV: &str = "OPENFO4_EXPOSURE_TRACE";

/// Whether the trace is on, from the flag lookup `read_flag(name, default)`
/// (`utils::env_flag` in production).
pub(super) fn trace_enabled(read_flag: impl Fn(&str, bool) -> bool) -> bool {
    read_flag(TRACE_ENV, false)
}

/// How the eye adapted in a frame: by the time step of its parameters, or at once.
#[derive(Debug, Copy, Clone, PartialEq)]
struct Step {
    /// Seconds, recovered from the parameters; unknown when the eye adapts at once.
    dt: Option<f32>,
    at_once: bool,
}

impl Step {
    fn of(params: &AutoExposureParams) -> Self {
        let at_once = params.adapts_at_once();
        Self {
            dt: (!at_once).then(|| darkening_dt(params.darkening)),
            at_once,
        }
    }
}

/// Follows the readbacks of the meter to the frames they were metered in. A frame starts with the
/// poll of the readback ring, which the renderer makes once per frame before it writes the
/// parameters of the frame and records its meter pass. The line of a frame is written when the
/// next frame starts. A frame whose meter pass was not recorded has no line, so `frame` skips it.
#[derive(Default)]
pub(super) struct ExposureTrace {
    frames_started: u64,
    frame_started: Option<Instant>,
    written_step: Cell<Option<Step>>,
    encoded_step: Option<Step>,
    slot_frames: [u64; SLOTS],
    latest: Option<(u64, ExposureReadout)>,
}

impl ExposureTrace {
    /// The parameters of the current frame were written.
    pub(super) fn step_written(&self, params: &AutoExposureParams) {
        self.written_step.set(Some(Step::of(params)));
    }

    /// The meter pass of the current frame was recorded, with its state copied into `slot` if
    /// the ring had one. Only now does the written step count as the step of the frame. Without a
    /// slot the frame's line still shows the previous readout. A redraw is one update and one
    /// render, so this runs at most once per frame and overwrites nothing.
    pub(super) fn encoded(&mut self, slot: Option<usize>) {
        self.encoded_step = self.written_step.take();
        if let Some(slot) = slot {
            self.slot_frames[slot] = self.frame();
        }
    }

    /// The index of the current frame, the one the last `start_frame` began.
    fn frame(&self) -> u64 {
        self.frames_started.saturating_sub(1)
    }

    /// The copy in `slot` arrived.
    pub(super) fn arrived(&mut self, slot: usize, readout: ExposureReadout) {
        self.latest = Some((self.slot_frames[slot], readout));
    }

    /// Starts the frame polled at `now` and returns the line of the frame before it: the newest
    /// readout that arrived by its end, so frames without an arrival repeat the previous one.
    /// `None` for a frame without a meter pass and until the first arrival.
    pub(super) fn start_frame(&mut self, now: Instant) -> Option<String> {
        let line = self.finished_line(now);
        self.written_step.set(None);
        self.frames_started += 1;
        self.frame_started = Some(now);
        line
    }

    fn finished_line(&mut self, now: Instant) -> Option<String> {
        let step = self.encoded_step.take();
        let (metered_frame, readout) = self.latest?;
        let frame_ms = (now - self.frame_started?).as_secs_f32() * 1000.0;
        Some(format_line(
            self.frame(),
            frame_ms,
            metered_frame,
            &readout,
            step?,
        ))
    }
}

fn format_line(
    frame: u64,
    frame_ms: f32,
    metered_frame: u64,
    readout: &ExposureReadout,
    step: Step,
) -> String {
    let dt_ms = step
        .dt
        .map_or_else(|| "none".to_owned(), |dt| format!("{:.3}", dt * 1000.0));
    format!(
        "exposure_trace frame={frame} frame_ms={frame_ms:.3} metered_frame={metered_frame} measured_lum={:.6} adapted_lum={:.6} exposure={:.4} dt_ms={dt_ms} at_once={}",
        readout.measured_luminance, readout.adapted_luminance, readout.exposure, step.at_once,
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::rendering::lighting::state::ExposureSettings;

    fn readout(measured_luminance: f32, adapted_luminance: f32, exposure: f32) -> ExposureReadout {
        ExposureReadout {
            adapted_luminance,
            exposure,
            measured_luminance,
        }
    }

    fn params(dt: f32) -> AutoExposureParams {
        ExposureSettings::default().gpu_params(dt)
    }

    fn lookup_with(set: &'static str, value: bool) -> impl Fn(&str, bool) -> bool {
        move |name, default| if name == set { value } else { default }
    }

    /// A frame as the renderer runs it: the poll starts it, then the parameters are written and
    /// the state is copied into `slot`. Returns the line of the frame before.
    fn run_frame(
        trace: &mut ExposureTrace,
        at: Instant,
        slot: usize,
        params: &AutoExposureParams,
    ) -> Option<String> {
        let line = trace.start_frame(at);
        trace.step_written(params);
        trace.encoded(Some(slot));
        line
    }

    #[test]
    fn the_trace_is_on_when_its_variable_is_set() {
        assert!(trace_enabled(lookup_with("OPENFO4_EXPOSURE_TRACE", true)));
    }

    #[test]
    fn the_trace_is_off_when_its_variable_is_off_or_absent() {
        assert!(!trace_enabled(lookup_with("OPENFO4_EXPOSURE_TRACE", false)));
        assert!(!trace_enabled(|_, default| default));
    }

    #[test]
    fn another_variable_does_not_switch_the_trace_on() {
        assert!(!trace_enabled(lookup_with("OPENFO4_PERF_LOG", true)));
    }

    #[test]
    fn the_line_holds_the_frame_times_the_luminances_the_exposure_and_the_step() {
        let step = Step {
            dt: Some(0.016_667),
            at_once: false,
        };

        let line = format_line(12, 18.5, 9, &readout(0.0391, 0.039, 2.3), step);

        assert_eq!(
            line,
            "exposure_trace frame=12 frame_ms=18.500 metered_frame=9 \
             measured_lum=0.039100 adapted_lum=0.039000 exposure=2.3000 \
             dt_ms=16.667 at_once=false"
        );
    }

    #[test]
    fn a_zero_time_step_is_printed_as_zero() {
        let start = Instant::now();
        let mut trace = ExposureTrace::default();
        run_frame(&mut trace, start, 0, &params(0.0));
        trace.arrived(0, readout(0.5, 0.25, 2.0));

        let line = trace.start_frame(start + Duration::from_millis(5)).unwrap();

        assert!(line.contains(" dt_ms=0.000 "), "{line}");
    }

    #[test]
    fn an_instant_adaptation_is_flagged_and_has_no_time_step() {
        let at_once = Step::of(&params(1.0 / 60.0).adapted_at_once());

        assert!(at_once.at_once);
        assert_eq!(at_once.dt, None);
        let line = format_line(0, 0.0, 0, &readout(1.0, 1.0, 1.0), at_once);
        assert!(line.ends_with("dt_ms=none at_once=true"), "{line}");
    }

    #[test]
    fn the_step_recovers_the_time_step_of_the_parameters() {
        let step = Step::of(&params(1.0 / 60.0));

        assert!(!step.at_once);
        let dt = step.dt.unwrap();
        assert!((dt - 1.0 / 60.0).abs() < 1e-6, "{dt}");
    }

    #[test]
    fn a_value_measured_in_frame_k_is_stamped_k() {
        let start = Instant::now();
        let at = |frame: u64| start + Duration::from_millis(10 * frame);
        let mut trace = ExposureTrace::default();
        run_frame(&mut trace, at(0), 0, &params(0.01));
        run_frame(&mut trace, at(1), 1, &params(0.02));
        run_frame(&mut trace, at(2), 2, &params(0.03));
        trace.arrived(1, readout(0.5, 0.25, 2.0));
        run_frame(&mut trace, at(3), 0, &params(0.04));

        let line = run_frame(&mut trace, at(4), 1, &params(0.05)).unwrap();

        assert!(line.contains("frame=3 "), "{line}");
        assert!(line.contains("metered_frame=1 "), "{line}");
    }

    #[test]
    fn the_line_of_the_metered_frame_holds_the_time_step_that_produced_the_value() {
        let start = Instant::now();
        let mut trace = ExposureTrace::default();
        let mut lines = Vec::new();
        for frame in 0..6_u64 {
            let dt = 0.01 * (frame + 1) as f32;
            let slot = frame as usize % SLOTS;
            let at = start + Duration::from_millis(frame);
            lines.extend(run_frame(&mut trace, at, slot, &params(dt)));
            match frame {
                1 => trace.arrived(0, readout(0.4, 0.3, 2.0)),
                4 => trace.arrived(2, readout(0.5, 0.25, 2.0)),
                _ => {}
            }
        }

        let line_of = |frame: u64| {
            lines
                .iter()
                .find(|line| line.starts_with(&format!("exposure_trace frame={frame} ")))
                .unwrap()
        };
        assert!(line_of(4).contains("metered_frame=2 "), "{lines:?}");
        assert!(line_of(2).contains("dt_ms=30.000 "), "{lines:?}");
    }

    #[test]
    fn a_frame_without_an_arrival_repeats_the_newest_readout() {
        let start = Instant::now();
        let mut trace = ExposureTrace::default();
        run_frame(&mut trace, start, 0, &params(0.01));
        trace.arrived(0, readout(0.5, 0.25, 2.0));
        let first = run_frame(
            &mut trace,
            start + Duration::from_millis(5),
            1,
            &params(0.01),
        );
        let second = run_frame(
            &mut trace,
            start + Duration::from_millis(9),
            2,
            &params(0.01),
        );

        let (first, second) = (first.unwrap(), second.unwrap());

        assert!(first.contains("frame=0 ") && second.contains("frame=1 "));
        assert!(first.contains("metered_frame=0 ") && second.contains("metered_frame=0 "));
        assert!(first.contains("frame_ms=5.000 ") && second.contains("frame_ms=4.000 "));
    }

    #[test]
    fn a_frame_without_a_meter_pass_has_no_line_and_the_next_one_keeps_its_own_step() {
        let start = Instant::now();
        let at = |frame: u64| start + Duration::from_millis(10 * frame);
        let mut trace = ExposureTrace::default();
        run_frame(&mut trace, at(0), 0, &params(0.01));
        trace.arrived(0, readout(0.5, 0.25, 2.0));
        trace.start_frame(at(1));
        trace.step_written(&params(0.02));

        let skipped = run_frame(&mut trace, at(2), 1, &params(0.03));
        let metered = run_frame(&mut trace, at(3), 2, &params(0.04));

        assert_eq!(skipped, None);
        let metered = metered.unwrap();
        assert!(metered.starts_with("exposure_trace frame=2 "), "{metered}");
        assert!(metered.contains(" dt_ms=30.000 "), "{metered}");
    }

    #[test]
    fn a_meter_pass_without_a_readback_slot_still_counts_as_the_frames_step() {
        let start = Instant::now();
        let mut trace = ExposureTrace::default();
        run_frame(&mut trace, start, 0, &params(0.01));
        trace.arrived(0, readout(0.5, 0.25, 2.0));
        trace.start_frame(start + Duration::from_millis(5));
        trace.step_written(&params(0.02));
        trace.encoded(None);

        let line = trace.start_frame(start + Duration::from_millis(10));

        let line = line.unwrap();
        assert!(line.contains(" dt_ms=20.000 "), "{line}");
        assert!(line.contains(" metered_frame=0 "), "{line}");
    }

    #[test]
    fn a_step_written_in_a_frame_without_a_meter_pass_is_not_carried_into_the_next() {
        let start = Instant::now();
        let at = |frame: u64| start + Duration::from_millis(10 * frame);
        let mut trace = ExposureTrace::default();
        run_frame(&mut trace, at(0), 0, &params(0.01));
        trace.arrived(0, readout(0.5, 0.25, 2.0));
        trace.start_frame(at(1));
        trace.step_written(&params(0.02));
        trace.start_frame(at(2));
        trace.encoded(Some(1));

        let line = trace.start_frame(at(3));

        assert_eq!(line, None);
    }

    #[test]
    fn a_frame_that_wrote_no_parameters_has_no_line() {
        let start = Instant::now();
        let mut trace = ExposureTrace::default();
        run_frame(&mut trace, start, 0, &params(0.01));
        trace.arrived(0, readout(0.5, 0.25, 2.0));
        trace.start_frame(start + Duration::from_millis(5));

        let line = trace.start_frame(start + Duration::from_millis(10));

        assert_eq!(line, None);
    }

    #[test]
    fn a_frame_started_without_an_arrival_so_far_has_no_line() {
        let start = Instant::now();
        let mut trace = ExposureTrace::default();
        run_frame(&mut trace, start, 0, &params(0.01));

        let line = trace.start_frame(start + Duration::from_millis(5));

        assert_eq!(line, None);
    }
}
