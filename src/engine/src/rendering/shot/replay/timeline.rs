//! The input timeline a replay shot plays: a text file of timed input events, one per line.
//!
//! ```text
//! openfo4-input-timeline 1
//! # seconds  event
//! 0.5    key KeyW down
//! 4.5    key KeyW up
//! 5.0    look 90 0 1.0       # right and up in degrees, spread evenly over 1.0 s
//! 7.0    angle z 180         # absolute heading, as `player.setangle z`
//! 7.0    angle x 0           # absolute pitch, positive looks down, as `player.setangle x`
//! 7.5    pointer 960 540     # cursor position in window pixels
//! 7.6    wheel 3             # mouse-wheel notches, positive up, may be fractional or negative
//! 8.0    record start        # every rendered frame until `record stop` is written
//! 9.0    screenshot after_turn
//! 10.0   record stop
//! 11.0   end
//! ```
//!
//! Times are seconds since the replay began and never go back. `#` starts a comment. The file
//! must end with `end`, with every key released and no recording open. A `look` or `angle` turns
//! by at most a million degrees. A screenshot name is a file name, so it is refused when it names a
//! Windows device (`NUL`, `CON`, `PRN`, `AUX`, `COM1` to `COM9`, `LPT1` to `LPT9`, with or without
//! an extension), and names differing only in case count as one name. A leading UTF-8 byte order
//! mark is ignored.

use std::collections::HashSet;
use std::fmt;

use winit::keyboard::KeyCode;

use super::key_names::{key_from_name, key_name};

pub const HEADER: &str = "openfo4-input-timeline 1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AngleAxis {
    /// Pitch, positive looks down.
    X,
    /// Heading, clockwise from north.
    Z,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordEdge {
    Start,
    Stop,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Key {
        code: KeyCode,
        pressed: bool,
    },
    /// A turn of the view by `right_deg` and `up_deg`, spread evenly over `over_s` seconds
    /// (at once when 0).
    Look {
        right_deg: f64,
        up_deg: f64,
        over_s: f64,
    },
    Angle {
        axis: AngleAxis,
        degrees: f64,
    },
    /// One mouse-wheel event of `lines` notches, positive away from the user.
    Wheel {
        lines: f64,
    },
    /// The cursor at `x`, `y` in window pixels, which are capture pixels: the window is as large
    /// as the capture.
    Pointer {
        x: f64,
        y: f64,
    },
    Record(RecordEdge),
    Screenshot(String),
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimedEvent {
    pub at_s: f64,
    pub event: Event,
}

/// A validated timeline: times in order, keys pressed before released, segments closed, one
/// `end` last.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    events: Vec<TimedEvent>,
}

impl Timeline {
    pub fn events(&self) -> &[TimedEvent] {
        &self.events
    }

    pub fn duration_s(&self) -> f64 {
        self.events.last().map_or(0.0, |last| last.at_s)
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum TimelineError {
    #[error("the first line that is not a comment must be {HEADER:?}")]
    MissingHeader,
    #[error("line {line}: {problem}")]
    Line { line: usize, problem: LineProblem },
    #[error("the timeline does not end with `end`")]
    MissingEnd,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LineProblem {
    BadTime(String),
    TimeGoesBack { at_s: f64, previous_s: f64 },
    UnknownEvent(String),
    Usage(&'static str),
    BadNumber(String),
    DegreesOutOfRange(String),
    UnknownKey(String),
    KeyAlreadyDown(String),
    KeyNotDown(String),
    AlreadyRecording,
    NotRecording,
    BadScreenshotName(String),
    DuplicateScreenshot(String),
    AfterEnd,
    KeysDownAtEnd(Vec<String>),
    RecordingAtEnd,
}

impl fmt::Display for LineProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadTime(text) => write!(f, "{text:?} is not a time of at least 0 seconds"),
            Self::TimeGoesBack { at_s, previous_s } => {
                write!(
                    f,
                    "time {at_s} comes before the previous event's {previous_s}"
                )
            }
            Self::UnknownEvent(name) => write!(
                f,
                "unknown event {name:?}; expected key, look, angle, wheel, pointer, record, screenshot or end"
            ),
            Self::Usage(usage) => write!(f, "usage: <seconds> {usage}"),
            Self::BadNumber(text) => write!(f, "{text:?} is not a finite number"),
            Self::DegreesOutOfRange(text) => {
                write!(f, "{text:?} is beyond {MAX_DEGREES} degrees either way")
            }
            Self::UnknownKey(name) => write!(f, "unknown key {name:?}"),
            Self::KeyAlreadyDown(name) => write!(f, "{name} is pressed while already down"),
            Self::KeyNotDown(name) => write!(f, "{name} is released while not down"),
            Self::AlreadyRecording => write!(f, "`record start` while a recording is open"),
            Self::NotRecording => write!(f, "`record stop` without an open recording"),
            Self::BadScreenshotName(name) => write!(
                f,
                "screenshot name {name:?} is not letters, digits, `_`, `.` and `-` starting with a letter or digit, or it names a Windows device"
            ),
            Self::DuplicateScreenshot(name) => write!(
                f,
                "screenshot name {name:?} is taken (names that differ only in case are the same file on Windows)"
            ),
            Self::AfterEnd => write!(f, "an event after `end`"),
            Self::KeysDownAtEnd(names) => {
                write!(f, "keys still down at `end`: {}", names.join(", "))
            }
            Self::RecordingAtEnd => write!(f, "a recording is still open at `end`"),
        }
    }
}

/// The largest turn a `look` or `angle` takes. An input-validation bound, not a game value: far
/// beyond any real view, and small enough that the radians and mouse counts made of it stay
/// finite and exact enough in the camera's `f32`.
const MAX_DEGREES: f64 = 1_000_000.0;

const KEY_USAGE: &str = "key <KeyCode name> down|up";
const LOOK_USAGE: &str = "look <right degrees> <up degrees> <over seconds>";
const ANGLE_USAGE: &str = "angle x|z <degrees>";
const WHEEL_USAGE: &str = "wheel <non-zero notches, positive up>";
const POINTER_USAGE: &str = "pointer <x pixels> <y pixels>";
const RECORD_USAGE: &str = "record start|stop";
const SCREENSHOT_USAGE: &str = "screenshot <name>";
const END_USAGE: &str = "end";

/// What the lines read so far leave held, open and taken.
#[derive(Default)]
struct Validation {
    previous_s: f64,
    keys_down: Vec<KeyCode>,
    recording: bool,
    /// Lower-cased: Windows file names do not tell `A.png` from `a.png`.
    screenshots: HashSet<String>,
    ended: bool,
}

impl Validation {
    fn accept(&mut self, timed: &TimedEvent) -> Result<(), LineProblem> {
        if self.ended {
            return Err(LineProblem::AfterEnd);
        }
        if timed.at_s < self.previous_s {
            return Err(LineProblem::TimeGoesBack {
                at_s: timed.at_s,
                previous_s: self.previous_s,
            });
        }
        self.previous_s = timed.at_s;
        match &timed.event {
            Event::Key {
                code,
                pressed: true,
            } => {
                if self.keys_down.contains(code) {
                    return Err(LineProblem::KeyAlreadyDown(key_name(*code)));
                }
                self.keys_down.push(*code);
            }
            Event::Key {
                code,
                pressed: false,
            } => {
                let Some(index) = self.keys_down.iter().position(|down| down == code) else {
                    return Err(LineProblem::KeyNotDown(key_name(*code)));
                };
                self.keys_down.remove(index);
            }
            Event::Record(RecordEdge::Start) if self.recording => {
                return Err(LineProblem::AlreadyRecording);
            }
            Event::Record(RecordEdge::Stop) if !self.recording => {
                return Err(LineProblem::NotRecording);
            }
            Event::Record(edge) => self.recording = *edge == RecordEdge::Start,
            Event::Screenshot(name) => {
                if !self.screenshots.insert(name.to_ascii_lowercase()) {
                    return Err(LineProblem::DuplicateScreenshot(name.clone()));
                }
            }
            Event::End => {
                if !self.keys_down.is_empty() {
                    let names = self.keys_down.iter().map(|code| key_name(*code)).collect();
                    return Err(LineProblem::KeysDownAtEnd(names));
                }
                if self.recording {
                    return Err(LineProblem::RecordingAtEnd);
                }
                self.ended = true;
            }
            Event::Look { .. }
            | Event::Angle { .. }
            | Event::Wheel { .. }
            | Event::Pointer { .. } => {}
        }
        Ok(())
    }
}

/// Reads a timeline from its text.
pub fn parse_timeline(text: &str) -> Result<Timeline, TimelineError> {
    // Windows editors and shells write a byte order mark in front of UTF-8 text.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(index, raw)| (index + 1, strip_comment(raw).trim()))
        .filter(|(_, content)| !content.is_empty());
    match lines.next() {
        Some((_, header)) if header.split_whitespace().eq(HEADER.split_whitespace()) => {}
        _ => return Err(TimelineError::MissingHeader),
    }
    let mut validation = Validation::default();
    let mut events = Vec::new();
    for (line, content) in lines {
        let timed = parse_line(content)
            .and_then(|timed| validation.accept(&timed).map(|()| timed))
            .map_err(|problem| TimelineError::Line { line, problem })?;
        events.push(timed);
    }
    if !validation.ended {
        return Err(TimelineError::MissingEnd);
    }
    Ok(Timeline { events })
}

fn strip_comment(raw: &str) -> &str {
    raw.split_once('#').map_or(raw, |(content, _)| content)
}

fn parse_line(content: &str) -> Result<TimedEvent, LineProblem> {
    let mut tokens = content.split_whitespace();
    let time = tokens.next().unwrap_or_default();
    let at_s = time
        .parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .ok_or_else(|| LineProblem::BadTime(time.to_owned()))?;
    let name = tokens.next().ok_or(LineProblem::Usage("<event> ..."))?;
    let args: Vec<&str> = tokens.collect();
    let event = match name {
        "key" => parse_key(&args)?,
        "look" => parse_look(&args)?,
        "angle" => parse_angle(&args)?,
        "wheel" => parse_wheel(&args)?,
        "pointer" => parse_pointer(&args)?,
        "record" => parse_record(&args)?,
        "screenshot" => parse_screenshot(&args)?,
        "end" if args.is_empty() => Event::End,
        "end" => return Err(LineProblem::Usage(END_USAGE)),
        other => return Err(LineProblem::UnknownEvent(other.to_owned())),
    };
    Ok(TimedEvent { at_s, event })
}

fn parse_key(args: &[&str]) -> Result<Event, LineProblem> {
    let [name, edge] = args else {
        return Err(LineProblem::Usage(KEY_USAGE));
    };
    let pressed = match *edge {
        "down" => true,
        "up" => false,
        _ => return Err(LineProblem::Usage(KEY_USAGE)),
    };
    let code = key_from_name(name).ok_or_else(|| LineProblem::UnknownKey((*name).to_owned()))?;
    Ok(Event::Key { code, pressed })
}

fn parse_look(args: &[&str]) -> Result<Event, LineProblem> {
    let [right, up, over] = args else {
        return Err(LineProblem::Usage(LOOK_USAGE));
    };
    let over_s = parse_number(over)?;
    if over_s < 0.0 {
        return Err(LineProblem::Usage(LOOK_USAGE));
    }
    Ok(Event::Look {
        right_deg: parse_degrees(right)?,
        up_deg: parse_degrees(up)?,
        over_s,
    })
}

fn parse_angle(args: &[&str]) -> Result<Event, LineProblem> {
    let [axis, degrees] = args else {
        return Err(LineProblem::Usage(ANGLE_USAGE));
    };
    let axis = match *axis {
        "x" => AngleAxis::X,
        "z" => AngleAxis::Z,
        _ => return Err(LineProblem::Usage(ANGLE_USAGE)),
    };
    Ok(Event::Angle {
        axis,
        degrees: parse_degrees(degrees)?,
    })
}

fn parse_wheel(args: &[&str]) -> Result<Event, LineProblem> {
    let [lines] = args else {
        return Err(LineProblem::Usage(WHEEL_USAGE));
    };
    let lines = parse_number_within_f32(lines)?;
    if lines as f32 == 0.0 {
        return Err(LineProblem::Usage(WHEEL_USAGE));
    }
    Ok(Event::Wheel { lines })
}

fn parse_pointer(args: &[&str]) -> Result<Event, LineProblem> {
    let [x, y] = args else {
        return Err(LineProblem::Usage(POINTER_USAGE));
    };
    Ok(Event::Pointer {
        x: parse_number_within_f32(x)?,
        y: parse_number_within_f32(y)?,
    })
}

fn parse_record(args: &[&str]) -> Result<Event, LineProblem> {
    match args {
        ["start"] => Ok(Event::Record(RecordEdge::Start)),
        ["stop"] => Ok(Event::Record(RecordEdge::Stop)),
        _ => Err(LineProblem::Usage(RECORD_USAGE)),
    }
}

fn parse_screenshot(args: &[&str]) -> Result<Event, LineProblem> {
    let [name] = args else {
        return Err(LineProblem::Usage(SCREENSHOT_USAGE));
    };
    if !is_file_name(name) {
        return Err(LineProblem::BadScreenshotName((*name).to_owned()));
    }
    Ok(Event::Screenshot((*name).to_owned()))
}

/// Letters, digits, `_ . -`, starting with a letter or digit and not naming a Windows device
/// (`NUL.png` is the null device there, and the picture would vanish): safe as a file name
/// everywhere.
fn is_file_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        && !is_windows_device(name)
}

fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let numbered = |prefix: &str| {
        stem.len() == prefix.len() + 1
            && stem[..prefix.len()].eq_ignore_ascii_case(prefix)
            && matches!(stem.as_bytes()[prefix.len()], b'1'..=b'9')
    };
    ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || numbered("COM")
        || numbered("LPT")
}

/// A number the game's `f32` handlers take: one too large for `f32` is no more usable than a
/// non-number, and would poison their state.
fn parse_number_within_f32(text: &str) -> Result<f64, LineProblem> {
    let number = parse_number(text)?;
    if (number as f32).is_finite() {
        Ok(number)
    } else {
        Err(LineProblem::BadNumber(text.to_owned()))
    }
}

fn parse_degrees(text: &str) -> Result<f64, LineProblem> {
    let degrees = parse_number(text)?;
    if degrees.abs() <= MAX_DEGREES {
        Ok(degrees)
    } else {
        Err(LineProblem::DegreesOutOfRange(text.to_owned()))
    }
}

fn parse_number(text: &str) -> Result<f64, LineProblem> {
    text.parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
        .ok_or_else(|| LineProblem::BadNumber(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timeline(body: &str) -> Result<Timeline, TimelineError> {
        parse_timeline(&format!("{HEADER}\n{body}"))
    }

    fn problem_of(body: &str) -> (usize, LineProblem) {
        match timeline(body) {
            Err(TimelineError::Line { line, problem }) => (line, problem),
            other => panic!("expected a line problem, got {other:?}"),
        }
    }

    #[test]
    fn every_event_kind_is_read_in_order_with_its_time() {
        let parsed = timeline(
            "# warm-up\n\
             0 key KeyW down\n\
             0.3 key ShiftLeft down   # sprint\n\
             1 look 90 -5.5 1.5\n\
             1 angle z 180\n\
             1 angle x 15\n\
             2 record start\n\
             2.5 screenshot turn_1.b\n\
             3 record stop\n\
             4 key ShiftLeft up\n\
             4 key KeyW up\n\
             5 end\n",
        )
        .unwrap();
        let expected = [
            (
                0.0,
                Event::Key {
                    code: KeyCode::KeyW,
                    pressed: true,
                },
            ),
            (
                0.3,
                Event::Key {
                    code: KeyCode::ShiftLeft,
                    pressed: true,
                },
            ),
            (
                1.0,
                Event::Look {
                    right_deg: 90.0,
                    up_deg: -5.5,
                    over_s: 1.5,
                },
            ),
            (
                1.0,
                Event::Angle {
                    axis: AngleAxis::Z,
                    degrees: 180.0,
                },
            ),
            (
                1.0,
                Event::Angle {
                    axis: AngleAxis::X,
                    degrees: 15.0,
                },
            ),
            (2.0, Event::Record(RecordEdge::Start)),
            (2.5, Event::Screenshot("turn_1.b".to_owned())),
            (3.0, Event::Record(RecordEdge::Stop)),
            (
                4.0,
                Event::Key {
                    code: KeyCode::ShiftLeft,
                    pressed: false,
                },
            ),
            (
                4.0,
                Event::Key {
                    code: KeyCode::KeyW,
                    pressed: false,
                },
            ),
            (5.0, Event::End),
        ];
        let actual: Vec<(f64, Event)> = parsed
            .events()
            .iter()
            .map(|timed| (timed.at_s, timed.event.clone()))
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(parsed.duration_s(), 5.0);
    }

    #[test]
    fn a_timeline_of_only_the_end_is_valid() {
        let parsed = timeline("0 end").unwrap();
        assert_eq!(parsed.events().len(), 1);
    }

    #[test]
    fn the_header_must_come_first() {
        assert_eq!(parse_timeline("0 end\n"), Err(TimelineError::MissingHeader));
        assert_eq!(parse_timeline(""), Err(TimelineError::MissingHeader));
        assert_eq!(
            parse_timeline("openfo4-input-timeline 2\n0 end"),
            Err(TimelineError::MissingHeader)
        );
        assert!(parse_timeline("# made by a tool\n\nopenfo4-input-timeline   1\n0 end").is_ok());
    }

    #[test]
    fn the_end_is_required_and_final() {
        assert_eq!(
            timeline("0 key KeyW down\n1 key KeyW up"),
            Err(TimelineError::MissingEnd)
        );
        assert_eq!(
            problem_of("1 end\n2 key KeyW down"),
            (3, LineProblem::AfterEnd)
        );
        assert_eq!(problem_of("1 end now"), (2, LineProblem::Usage(END_USAGE)));
    }

    #[test]
    fn times_must_be_non_negative_numbers_that_never_go_back() {
        assert_eq!(
            problem_of("-1 end").1,
            LineProblem::BadTime("-1".to_owned())
        );
        assert_eq!(
            problem_of("soon end").1,
            LineProblem::BadTime("soon".to_owned())
        );
        assert_eq!(
            problem_of("inf end").1,
            LineProblem::BadTime("inf".to_owned())
        );
        assert_eq!(
            problem_of("2 key KeyW down\n1 key KeyW up\n3 end"),
            (
                3,
                LineProblem::TimeGoesBack {
                    at_s: 1.0,
                    previous_s: 2.0
                }
            )
        );
    }

    #[test]
    fn keys_are_pressed_before_released_and_all_released_at_the_end() {
        assert_eq!(
            problem_of("0 key KeyW down\n1 key KeyW down").1,
            LineProblem::KeyAlreadyDown("KeyW".to_owned())
        );
        assert_eq!(
            problem_of("0 key KeyW up").1,
            LineProblem::KeyNotDown("KeyW".to_owned())
        );
        assert_eq!(
            problem_of("0 key KeyW down\n0 key Tab down\n0 key KeyW up\n1 end"),
            (5, LineProblem::KeysDownAtEnd(vec!["Tab".to_owned()]))
        );
        assert_eq!(
            problem_of("0 key W down").1,
            LineProblem::UnknownKey("W".to_owned())
        );
        assert_eq!(
            problem_of("0 key KeyW tap").1,
            LineProblem::Usage(KEY_USAGE)
        );
    }

    #[test]
    fn recordings_open_and_close_in_turn_and_are_closed_at_the_end() {
        assert_eq!(
            problem_of("0 record start\n1 record start").1,
            LineProblem::AlreadyRecording
        );
        assert_eq!(problem_of("0 record stop").1, LineProblem::NotRecording);
        assert_eq!(
            problem_of("0 record start\n1 end").1,
            LineProblem::RecordingAtEnd
        );
        assert_eq!(
            problem_of("0 record pause").1,
            LineProblem::Usage(RECORD_USAGE)
        );
    }

    #[test]
    fn screenshot_names_are_safe_file_names_and_unique() {
        for name in ["../up", "_lead", "a/b", "a:b"] {
            assert_eq!(
                problem_of(&format!("0 screenshot {name}")).1,
                LineProblem::BadScreenshotName(name.to_owned()),
                "{name}"
            );
        }
        assert_eq!(
            problem_of("0 screenshot a\n1 screenshot a").1,
            LineProblem::DuplicateScreenshot("a".to_owned())
        );
    }

    #[test]
    fn looks_and_angles_take_finite_numbers_and_a_non_negative_duration() {
        assert_eq!(
            problem_of("0 look 1 x 1").1,
            LineProblem::BadNumber("x".to_owned())
        );
        assert_eq!(
            problem_of("0 look 1 2 -1").1,
            LineProblem::Usage(LOOK_USAGE)
        );
        assert_eq!(problem_of("0 look 1 2").1, LineProblem::Usage(LOOK_USAGE));
        assert_eq!(problem_of("0 angle y 3").1, LineProblem::Usage(ANGLE_USAGE));
        assert_eq!(
            problem_of("0 angle z nan").1,
            LineProblem::BadNumber("nan".to_owned())
        );
        assert_eq!(
            problem_of("0 jump").1,
            LineProblem::UnknownEvent("jump".to_owned())
        );
    }

    #[test]
    fn screenshot_names_differing_in_case_collide_and_device_names_are_refused() {
        assert_eq!(
            problem_of("0 screenshot Turn\n1 screenshot tURN").1,
            LineProblem::DuplicateScreenshot("tURN".to_owned())
        );
        for name in ["nul", "CON.final", "Aux", "com1", "LPT9.x", "prn"] {
            assert_eq!(
                problem_of(&format!("0 screenshot {name}")).1,
                LineProblem::BadScreenshotName(name.to_owned()),
                "{name}"
            );
        }
        for name in ["null", "console", "com0", "com10", "lpt", "a.nul", "com1x"] {
            assert!(
                timeline(&format!("0 screenshot {name}\n1 end")).is_ok(),
                "{name}"
            );
        }
    }

    #[test]
    fn every_numbered_device_and_every_extension_of_a_device_is_refused() {
        let numbered = ["COM", "LPT"]
            .iter()
            .flat_map(|prefix| (1..=9).map(move |digit| format!("{prefix}{digit}")));
        for device in ["CON", "PRN", "AUX", "NUL"]
            .map(str::to_owned)
            .into_iter()
            .chain(numbered)
        {
            for name in [
                device.clone(),
                device.to_ascii_lowercase(),
                format!("{device}."),
                format!("{device}.png"),
                format!("{device}.tar.gz"),
            ] {
                assert_eq!(
                    problem_of(&format!("0 screenshot {name}")).1,
                    LineProblem::BadScreenshotName(name.clone()),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn names_that_only_start_like_a_device_are_taken() {
        for name in [
            "nul-1", "con_x", "com", "lpt01", "aux2", "prn1", "x.com1", "1com1",
        ] {
            assert!(
                timeline(&format!("0 screenshot {name}\n1 end")).is_ok(),
                "{name}"
            );
        }
    }

    #[test]
    fn names_differing_in_case_collide_with_any_earlier_name_not_only_the_last() {
        let (line, problem) =
            problem_of("0 screenshot Turn\n1 screenshot other\n2 screenshot TURN");
        assert_eq!(
            (line, problem),
            (4, LineProblem::DuplicateScreenshot("TURN".to_owned()))
        );
    }

    #[test]
    fn a_refused_value_is_named_with_its_line_in_the_message() {
        for (body, value) in [
            ("0 screenshot CON.png", "\"CON.png\""),
            ("0 screenshot a\n1 screenshot A", "\"A\""),
            ("0 look 2000000 0 1", "\"2000000\""),
        ] {
            let message = timeline(body).unwrap_err().to_string();
            let line = body.lines().count() + 1;
            assert!(message.starts_with(&format!("line {line}: ")), "{message}");
            assert!(message.contains(value), "{message}");
        }
    }

    #[test]
    fn turns_beyond_a_million_degrees_are_refused_and_a_million_is_taken() {
        for line in [
            "0 look 1000001 0 1",
            "0 look 0 -1e300 1",
            "0 angle z 1e7",
            "0 angle x -1000000.5",
        ] {
            assert!(
                matches!(problem_of(line).1, LineProblem::DegreesOutOfRange(_)),
                "{line}"
            );
        }
        assert!(timeline("0 look 1000000 -1000000 0\n0 angle z -1000000\n1 end").is_ok());
    }

    #[test]
    fn a_timeline_saved_with_windows_line_ends_and_a_byte_order_mark_reads_the_same() {
        let unix = "openfo4-input-timeline 1\n0 key KeyW down # go\n1 key KeyW up\n2 end\n";
        let windows = format!("\u{feff}{}", unix.replace('\n', "\r\n"));
        assert_eq!(parse_timeline(&windows), parse_timeline(unix));
        assert!(parse_timeline(unix).is_ok());
    }

    #[test]
    fn a_byte_order_mark_counts_only_at_the_start_of_the_file() {
        let bom = "\u{feff}";
        assert_eq!(
            parse_timeline(&format!("{bom}{bom}{HEADER}\n0 end\n")),
            Err(TimelineError::MissingHeader)
        );
        assert_eq!(
            parse_timeline(&format!("{HEADER}\n{bom}0 end\n")),
            Err(TimelineError::Line {
                line: 2,
                problem: LineProblem::BadTime(format!("{bom}0")),
            })
        );
        assert_eq!(parse_timeline(bom), Err(TimelineError::MissingHeader));
    }

    #[test]
    fn lines_are_counted_from_the_first_line_after_a_byte_order_mark() {
        let text = format!("\u{feff}# saved by an editor\n{HEADER}\n0 jump\n");
        assert_eq!(
            parse_timeline(&text),
            Err(TimelineError::Line {
                line: 3,
                problem: LineProblem::UnknownEvent("jump".to_owned()),
            })
        );
    }

    #[test]
    fn a_comment_only_body_is_a_timeline_without_end() {
        assert_eq!(
            timeline("# nothing\n\n   # more"),
            Err(TimelineError::MissingEnd)
        );
    }

    #[test]
    fn a_wheel_line_reads_signed_and_fractional_notches() {
        let parsed = timeline("1 wheel 3\n2 wheel -1\n3 wheel 0.5\n4 end").unwrap();
        let notches: Vec<f64> = parsed
            .events()
            .iter()
            .filter_map(|timed| match timed.event {
                Event::Wheel { lines } => Some(lines),
                _ => None,
            })
            .collect();
        assert_eq!(notches, [3.0, -1.0, 0.5]);
    }

    #[test]
    fn a_wheel_line_needs_exactly_one_non_zero_finite_number() {
        assert_eq!(problem_of("0 wheel 0").1, LineProblem::Usage(WHEEL_USAGE));
        assert_eq!(problem_of("0 wheel -0").1, LineProblem::Usage(WHEEL_USAGE));
        assert_eq!(problem_of("0 wheel").1, LineProblem::Usage(WHEEL_USAGE));
        assert_eq!(problem_of("0 wheel 1 2").1, LineProblem::Usage(WHEEL_USAGE));
        assert_eq!(
            problem_of("0 wheel up").1,
            LineProblem::BadNumber("up".to_owned())
        );
        assert_eq!(
            problem_of("0 wheel inf").1,
            LineProblem::BadNumber("inf".to_owned())
        );
        assert_eq!(
            problem_of("0 wheel 1e300").1,
            LineProblem::BadNumber("1e300".to_owned())
        );
        assert_eq!(
            problem_of("0 wheel 1e-300").1,
            LineProblem::Usage(WHEEL_USAGE),
            "a notch too small for the handler's type is no notch"
        );
    }

    #[test]
    fn a_pointer_line_reads_a_window_position() {
        let parsed = timeline("1 pointer 960 540.5\n2 pointer 0 0\n3 end").unwrap();
        let positions: Vec<(f64, f64)> = parsed
            .events()
            .iter()
            .filter_map(|timed| match timed.event {
                Event::Pointer { x, y } => Some((x, y)),
                _ => None,
            })
            .collect();
        assert_eq!(positions, [(960.0, 540.5), (0.0, 0.0)]);
    }

    #[test]
    fn a_pointer_line_needs_exactly_two_finite_numbers() {
        assert_eq!(
            problem_of("0 pointer 1").1,
            LineProblem::Usage(POINTER_USAGE)
        );
        assert_eq!(
            problem_of("0 pointer 1 2 3").1,
            LineProblem::Usage(POINTER_USAGE)
        );
        assert_eq!(
            problem_of("0 pointer left 2").1,
            LineProblem::BadNumber("left".to_owned())
        );
        assert_eq!(
            problem_of("0 pointer 1 nan").1,
            LineProblem::BadNumber("nan".to_owned())
        );
        assert_eq!(
            problem_of("0 pointer -1e300 2").1,
            LineProblem::BadNumber("-1e300".to_owned())
        );
    }

    #[test]
    fn the_unknown_event_message_lists_the_wheel_and_the_pointer() {
        let message = problem_of("0 jump").1.to_string();
        assert!(
            message.contains("wheel") && message.contains("pointer"),
            "{message}"
        );
    }
}
