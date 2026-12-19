//! The per-frame trace of the exposure meter, switched on by `OPENFO4_EXPOSURE_TRACE`.

use std::time::{Duration, Instant};

use crate::rendering::{lighting::state::ExposureReadout, readback_ring::SLOTS};

pub(super) const TRACE_ENV: &str = "OPENFO4_EXPOSURE_TRACE";

/// Whether the trace is on, from the flag lookup `read_flag(name, default)`
/// (`utils::env_flag` in production).
pub(super) fn trace_enabled(read_flag: impl Fn(&str, bool) -> bool) -> bool {
    read_flag(TRACE_ENV, false)
}

/// Follows the readbacks of the meter to the frames they were metered in. A frame is one poll of
/// the readback ring, which the renderer makes once per frame.
#[derive(Default)]
pub(super) struct ExposureTrace {
    frame: u64,
    slot_frames: [u64; SLOTS],
    last_poll: Option<Instant>,
    latest: Option<(u64, ExposureReadout)>,
}

impl ExposureTrace {
    /// The state of the current frame was copied into `slot`.
    pub(super) fn encoded(&mut self, slot: usize) {
        self.slot_frames[slot] = self.frame;
    }

    /// The copy in `slot` arrived.
    pub(super) fn arrived(&mut self, slot: usize, readout: ExposureReadout) {
        self.latest = Some((self.slot_frames[slot], readout));
    }

    /// Ends the frame polled at `now`. The line shows the newest readout that arrived so far, so
    /// frames without an arrival repeat the previous one; `None` until the first arrival.
    pub(super) fn end_frame(&mut self, now: Instant) -> Option<String> {
        let frame_time = self
            .last_poll
            .replace(now)
            .map_or(Duration::ZERO, |previous| now - previous);
        let line = self.latest.map(|(metered_frame, readout)| {
            format_line(self.frame, frame_time, metered_frame, &readout)
        });
        self.frame += 1;
        line
    }
}

fn format_line(
    frame: u64,
    frame_time: Duration,
    metered_frame: u64,
    readout: &ExposureReadout,
) -> String {
    format!(
        "exposure_trace frame={frame} frame_ms={:.3} metered_frame={metered_frame} measured_lum={:.6} adapted_lum={:.6} exposure={:.4}",
        frame_time.as_secs_f64() * 1000.0,
        readout.measured_luminance,
        readout.adapted_luminance,
        readout.exposure,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readout(measured_luminance: f32, adapted_luminance: f32, exposure: f32) -> ExposureReadout {
        ExposureReadout {
            adapted_luminance,
            exposure,
            measured_luminance,
        }
    }

    fn lookup_with(set: &'static str, value: bool) -> impl Fn(&str, bool) -> bool {
        move |name, default| if name == set { value } else { default }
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
    fn the_line_holds_frame_time_measured_adapted_and_exposure() {
        let line = format_line(
            12,
            Duration::from_micros(16_667),
            9,
            &readout(0.0391, 0.039, 2.3),
        );

        assert_eq!(
            line,
            "exposure_trace frame=12 frame_ms=16.667 metered_frame=9 \
             measured_lum=0.039100 adapted_lum=0.039000 exposure=2.3000"
        );
    }

    #[test]
    fn a_readback_is_traced_with_the_frame_it_was_metered_in() {
        let start = Instant::now();
        let mut trace = ExposureTrace::default();
        assert_eq!(trace.end_frame(start), None);
        trace.encoded(1);
        assert_eq!(trace.end_frame(start + Duration::from_millis(10)), None);
        trace.encoded(2);
        trace.end_frame(start + Duration::from_millis(30));
        trace.arrived(1, readout(0.5, 0.25, 2.0));

        let line = trace.end_frame(start + Duration::from_millis(50)).unwrap();

        assert!(
            line.contains("frame=3 frame_ms=20.000 metered_frame=1 "),
            "{line}"
        );
    }

    #[test]
    fn a_frame_without_an_arrival_repeats_the_newest_readout() {
        let start = Instant::now();
        let mut trace = ExposureTrace::default();
        trace.encoded(0);
        trace.arrived(0, readout(0.5, 0.25, 2.0));

        let first = trace.end_frame(start).unwrap();
        let second = trace.end_frame(start + Duration::from_millis(5)).unwrap();

        assert!(first.contains("frame=0 ") && second.contains("frame=1 "));
        assert_eq!(
            first.split("metered_frame=").nth(1),
            second.split("metered_frame=").nth(1)
        );
    }
}
