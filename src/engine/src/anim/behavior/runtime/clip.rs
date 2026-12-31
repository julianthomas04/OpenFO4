//! Clip generator playback: local time per playback mode, triggers as graph events, and clip
//! markers as annotations.

use crate::anim::behavior::clips::BoundClip;
use crate::anim::behavior::format::PlaybackMode;
use crate::anim::behavior::graph::{NodeKind, Trigger, clip_params};
use crate::anim::behavior::names::{EventId, NameTable};
use crate::anim::clip::{Clip, Cycle};
use crate::anim::sampler::ClipCursors;

/// Bounds the trigger work of one advance however short a looping clip is.
const MAX_WRAPS_PER_ADVANCE: u32 = 8;

/// How a clip-playing node moves its clip.
#[derive(Clone, Copy, Debug)]
pub(in crate::anim::behavior) struct Playback<'a> {
    pub mode: PlaybackMode,
    pub triggers: &'a [Trigger],
}

/// The graph event each marker of `clip` raises when crossed: the one whose name equals the
/// marker's text without regard to ASCII case. `None` for a marker that names no event of the
/// graph.
///
/// Why case is ignored, from the Vault 111 exterior elevator, whose clip key `Stage5` names the
/// graph event `stage5`: the effect is measured: sending the event produces the predicted sound
/// sequence at the predicted time (3.960 s against 3.967 s), a control without it is silent, and
/// the disabled trigger is ruled out; that the graph matches the key ignoring case is inferred
/// from this, since the event name sent and the key in the data differ only in case; a different
/// sender is not excluded.
pub(in crate::anim::behavior) fn marker_events(
    clip: &Clip,
    names: &NameTable,
) -> Vec<Option<EventId>> {
    clip.markers()
        .iter()
        .map(|marker| names.event_ignoring_case(&marker.text))
        .collect()
}

#[derive(Clone, Debug, Default)]
pub(in crate::anim::behavior) struct ClipState {
    pub bound: Option<BoundClip>,
    /// Per marker of the bound clip, the event it raises; empty when its markers raise none.
    marker_events: Vec<Option<EventId>>,
    pub cursors: Option<ClipCursors>,
    /// Clip time in seconds, inside the cropped window.
    pub time: f32,
    /// Ping-pong direction: 1 forwards, -1 backwards.
    direction: f32,
    /// Set on activation: events exactly at the start time fire on the first advance.
    fresh: bool,
    /// Completed cycles since activation; acyclic triggers only fire in the first.
    cycles: u32,
}

/// One stretch of clip time crossed during an advance.
#[derive(Clone, Copy, Debug)]
struct Segment {
    from: f32,
    to: f32,
    include_from: bool,
    /// Completed cycles when the segment was crossed.
    cycle: u32,
}

impl Segment {
    fn contains(&self, t: f32) -> bool {
        let past_from = if self.to >= self.from {
            t > self.from
        } else {
            t < self.from
        };
        let within_to = if self.to >= self.from {
            t <= self.to
        } else {
            t >= self.to
        };
        #[allow(clippy::float_cmp, reason = "an event exactly at the start time")]
        let at_from = self.include_from && t == self.from;
        (past_from || at_from) && within_to
    }
}

/// Something the clip time crossed during an advance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::anim::behavior) enum Crossed {
    /// A trigger's event, with the clip time the trigger sits at.
    Trigger { event: EventId, time: f32 },
    /// Index into the clip's markers.
    Marker(usize),
}

/// Segments of one advance: at most one per wrap plus the final stretch.
const MAX_SEGMENTS: usize = MAX_WRAPS_PER_ADVANCE as usize + 2;

#[derive(Clone, Copy, Debug)]
struct Segments {
    items: [Segment; MAX_SEGMENTS],
    len: usize,
}

impl Segments {
    fn new() -> Self {
        let empty = Segment {
            from: 0.0,
            to: 0.0,
            include_from: false,
            cycle: 0,
        };
        Self {
            items: [empty; MAX_SEGMENTS],
            len: 0,
        }
    }

    fn push(&mut self, segment: Segment) {
        debug_assert!(
            self.len < MAX_SEGMENTS,
            "the wrap bound limits the segments"
        );
        if self.len < MAX_SEGMENTS {
            self.items[self.len] = segment;
            self.len += 1;
        }
    }

    fn as_slice(&self) -> &[Segment] {
        &self.items[..self.len]
    }
}

/// Cuts whole cycles off a long advance so it wraps at most [`MAX_WRAPS_PER_ADVANCE`] times while
/// ending at the same place; the dropped cycles would only repeat events already fired.
fn bounded_distance(distance: f32, period: f32, periods_kept: u32) -> f32 {
    let limit = period * periods_kept as f32;
    if distance > limit {
        period * (periods_kept - 1) as f32 + distance.rem_euclid(period)
    } else {
        distance
    }
}

/// The cropped window `[start, end]` of the clip, in clip time.
fn window(duration: f32, params: &[f32]) -> (f32, f32) {
    let start = params[clip_params::CROP_START].clamp(0.0, duration);
    let end = (duration - params[clip_params::CROP_END]).max(start);
    (start, end)
}

fn effective_speed(params: &[f32], span: f32) -> f32 {
    let speed = params[clip_params::SPEED];
    let enforced = params[clip_params::ENFORCED_DURATION];
    if enforced > 0.0 && span > 0.0 {
        speed * span / enforced
    } else {
        speed
    }
}

impl ClipState {
    pub fn bind(&mut self, bound: Option<BoundClip>, marker_events: Vec<Option<EventId>>) {
        self.cursors = bound.as_ref().map(|bound| ClipCursors::new(&bound.clip));
        self.bound = bound;
        self.marker_events = marker_events;
    }

    /// Binds to what `other` is bound to, marker events included.
    pub fn bind_like(&mut self, other: &Self) {
        self.bind(other.bound.clone(), other.marker_events.clone());
    }

    /// The event the marker at `index` of the bound clip raises.
    pub fn marker_event(&self, index: usize) -> Option<EventId> {
        self.marker_events.get(index).copied().flatten()
    }

    /// How the node of `kind` moves the bound clip; `None` for a node that plays no clip. A
    /// sequence plays as its clip's cycle says: a looping clip loops, any other plays once.
    pub fn playback<'a>(&self, kind: &'a NodeKind) -> Option<Playback<'a>> {
        match kind {
            NodeKind::Clip(node) => Some(Playback {
                mode: node.mode,
                triggers: &node.triggers,
            }),
            NodeKind::Sequence(_) => Some(Playback {
                mode: match self.bound.as_ref().map(|bound| bound.clip.cycle()) {
                    Some(Cycle::Loop) => PlaybackMode::Looping,
                    Some(Cycle::Clamp) | None => PlaybackMode::SinglePlay,
                },
                triggers: &[],
            }),
            _ => None,
        }
    }

    pub fn activate(&mut self, params: &[f32]) {
        let duration = self.bound.as_ref().map_or(0.0, |b| b.clip.duration());
        let (start, end) = window(duration, params);
        self.time = (start + params[clip_params::START_TIME]).clamp(start, end);
        self.direction = 1.0;
        self.fresh = true;
        self.cycles = 0;
    }

    /// Seconds one cycle takes at the current speed; `None` when the clip cannot be synced.
    pub fn sync_duration(&self, playback: Playback<'_>, params: &[f32]) -> Option<f32> {
        let bound = self.bound.as_ref()?;
        let (start, end) = window(bound.clip.duration(), params);
        let span = end - start;
        let speed = effective_speed(params, span).abs();
        (playback.mode != PlaybackMode::UserControlled && span > 0.0 && speed > 0.0)
            .then_some(span / speed)
    }

    /// Seconds a single-play clip still plays before it holds its end at the current speed;
    /// `None` for any other playback mode, an unbound clip or one that does not move forwards.
    pub fn single_play_left(&self, playback: Playback<'_>, params: &[f32]) -> Option<f32> {
        if playback.mode != PlaybackMode::SinglePlay {
            return None;
        }
        let bound = self.bound.as_ref()?;
        let (start, end) = window(bound.clip.duration(), params);
        let speed = effective_speed(params, end - start);
        (speed > 0.0).then(|| (end - self.time).max(0.0) / speed)
    }

    pub fn set_phase(&mut self, params: &[f32], phase: f32) {
        if let Some(bound) = &self.bound
            && phase.is_finite()
        {
            let (start, end) = window(bound.clip.duration(), params);
            self.time = start + phase.clamp(0.0, 1.0) * (end - start);
        }
    }

    /// Advances clip time by `dt` and reports every trigger and marker crossed, in order.
    pub fn advance(
        &mut self,
        playback: Playback<'_>,
        params: &[f32],
        dt: f32,
        crossed: &mut impl FnMut(Crossed),
    ) {
        let Some(duration) = self.bound.as_ref().map(|bound| bound.clip.duration()) else {
            return;
        };
        let (start, end) = window(duration, params);
        let delta = dt * effective_speed(params, end - start);
        let delta = if delta.is_finite() { delta } else { 0.0 };
        let mut segments = Segments::new();
        match playback.mode {
            PlaybackMode::SinglePlay => {
                let to = (self.time + delta).clamp(start, end);
                segments.push(self.segment_to(to));
            }
            PlaybackMode::UserControlled => {
                let fraction = params[clip_params::USER_FRACTION].clamp(0.0, 1.0);
                segments.push(self.segment_to(start + fraction * (end - start)));
            }
            PlaybackMode::Looping => self.advance_looping(delta, start, end, &mut segments),
            PlaybackMode::PingPong => self.advance_ping_pong(delta, start, end, &mut segments),
        }
        self.fresh = false;
        self.fire(playback.triggers, start, end, segments.as_slice(), crossed);
    }

    fn segment_to(&mut self, to: f32) -> Segment {
        let segment = Segment {
            from: self.time,
            to,
            include_from: self.fresh,
            cycle: self.cycles,
        };
        self.time = to;
        segment
    }

    fn advance_looping(&mut self, delta: f32, start: f32, end: f32, segments: &mut Segments) {
        if end <= start {
            segments.push(self.segment_to(start));
            return;
        }
        let forward = delta >= 0.0;
        let mut remaining = bounded_distance(delta.abs(), end - start, MAX_WRAPS_PER_ADVANCE);
        let mut include_from = self.fresh;
        for wraps in 0..=MAX_WRAPS_PER_ADVANCE {
            let boundary = if forward { end } else { start };
            let room = (boundary - self.time).abs();
            if remaining < room || wraps == MAX_WRAPS_PER_ADVANCE {
                let to = self.time + remaining.min(room).copysign(delta);
                segments.push(Segment {
                    from: self.time,
                    to,
                    include_from,
                    cycle: self.cycles,
                });
                self.time = to;
                return;
            }
            segments.push(Segment {
                from: self.time,
                to: boundary,
                include_from,
                cycle: self.cycles,
            });
            remaining -= room;
            self.time = if forward { start } else { end };
            include_from = true;
            self.cycles += 1;
        }
    }

    fn advance_ping_pong(&mut self, delta: f32, start: f32, end: f32, segments: &mut Segments) {
        if end <= start {
            segments.push(self.segment_to(start));
            return;
        }
        // A ping-pong period (there and back) turns twice.
        let mut remaining =
            bounded_distance(delta.abs(), 2.0 * (end - start), MAX_WRAPS_PER_ADVANCE / 2);
        let mut include_from = self.fresh;
        let sign = delta.signum();
        for turns in 0..=MAX_WRAPS_PER_ADVANCE {
            let forward = self.direction * sign >= 0.0;
            let boundary = if forward { end } else { start };
            let room = (boundary - self.time).abs();
            if remaining < room || turns == MAX_WRAPS_PER_ADVANCE {
                let step = remaining.min(room);
                let to = if forward {
                    self.time + step
                } else {
                    self.time - step
                };
                segments.push(Segment {
                    from: self.time,
                    to,
                    include_from,
                    cycle: self.cycles,
                });
                self.time = to;
                return;
            }
            segments.push(Segment {
                from: self.time,
                to: boundary,
                include_from,
                cycle: self.cycles,
            });
            remaining -= room;
            self.time = boundary;
            self.direction = -self.direction;
            include_from = false;
            if !forward {
                self.cycles += 1;
            }
        }
    }

    fn fire(
        &self,
        triggers: &[Trigger],
        start: f32,
        end: f32,
        segments: &[Segment],
        crossed: &mut impl FnMut(Crossed),
    ) {
        let Some(bound) = &self.bound else {
            return;
        };
        for segment in segments {
            for trigger in triggers {
                if trigger.acyclic && segment.cycle > 0 {
                    continue;
                }
                let time = if trigger.relative_to_end {
                    end + trigger.local_time
                } else {
                    start + trigger.local_time
                };
                if segment.contains(time) {
                    crossed(Crossed::Trigger {
                        event: trigger.event,
                        time,
                    });
                }
            }
            for (index, marker) in bound.clip.markers().iter().enumerate() {
                if segment.contains(marker.time) {
                    crossed(Crossed::Marker(index));
                }
            }
        }
    }
}
