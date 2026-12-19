//! Writes what a replay records into its output folder:
//!
//! ```text
//! <folder>/input-events.csv          monotonic_s,wall_s,event,detail: every input applied
//! <folder>/<name>.png                one per `screenshot`
//! <folder>/seg01/000000.png ...      every frame rendered while `record` was on
//! <folder>/seg01/frames.csv          index,time_s,dt_s,sim_steps (index = PNG number)
//! <folder>/seg01/trace.csv           index,time_s, then the trace columns
//! ```
//!
//! PNGs are encoded on worker threads; a full queue makes the frame wait, so memory stays bounded.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender};
use image::RgbaImage;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder};

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error("cannot write {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot encode {path}: {source}")]
    Encode {
        path: PathBuf,
        source: image::ImageError,
    },
    #[error("a PNG writer thread stopped unexpectedly")]
    WriterGone,
}

/// Frames waiting for a writer; each holds a full frame in memory.
const QUEUE_FRAMES: usize = 8;
const MAX_WRITERS: usize = 4;

/// One rendered frame of a recording.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameStamp {
    /// Replay time when the frame was simulated.
    pub time_s: f64,
    pub dt_s: f64,
    pub sim_steps: u32,
}

/// A CSV file written row by row; its path names it in errors.
struct CsvFile {
    path: PathBuf,
    writer: BufWriter<File>,
}

impl CsvFile {
    fn create(path: PathBuf, header: &[&str]) -> Result<Self, RecorderError> {
        let file = File::create(&path).map_err(|source| RecorderError::Io {
            path: path.clone(),
            source,
        })?;
        let mut csv = Self {
            path,
            writer: BufWriter::new(file),
        };
        csv.row(header.iter().copied())?;
        Ok(csv)
    }

    fn row<'a>(&mut self, fields: impl IntoIterator<Item = &'a str>) -> Result<(), RecorderError> {
        let line = fields
            .into_iter()
            .map(csv_field)
            .collect::<Vec<_>>()
            .join(",");
        writeln!(self.writer, "{line}").map_err(|source| self.error(source))
    }

    fn finish(mut self) -> Result<(), RecorderError> {
        self.writer.flush().map_err(|source| self.error(source))
    }

    fn error(&self, source: std::io::Error) -> RecorderError {
        RecorderError::Io {
            path: self.path.clone(),
            source,
        }
    }
}

/// Quotes a field that holds a comma, a quote or a line break.
fn csv_field(field: &str) -> std::borrow::Cow<'_, str> {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\"")).into()
    } else {
        field.into()
    }
}

struct Segment {
    dir: PathBuf,
    frames: CsvFile,
    trace: CsvFile,
    next_frame: u32,
}

/// Encodes PNGs on worker threads.
struct PngSink {
    jobs: Option<Sender<(PathBuf, RgbaImage)>>,
    failures: Receiver<RecorderError>,
    writers: Vec<JoinHandle<()>>,
}

impl PngSink {
    fn start() -> Result<Self, RecorderError> {
        let (jobs, queue) = crossbeam_channel::bounded::<(PathBuf, RgbaImage)>(QUEUE_FRAMES);
        let (report, failures) = crossbeam_channel::unbounded();
        let count = std::thread::available_parallelism()
            .map_or(1, |cores| cores.get() / 2)
            .clamp(1, MAX_WRITERS);
        let writers = (0..count)
            .map(|index| {
                let queue = queue.clone();
                let report = report.clone();
                std::thread::Builder::new()
                    .name(format!("replay-png-{index}"))
                    .spawn(move || {
                        for (path, image) in queue {
                            if let Err(error) = write_png(&path, &image) {
                                // The receiver lives as long as the sink; a failed send means the
                                // replay is already shutting down.
                                let _ = report.send(error);
                            }
                        }
                    })
                    .map_err(|source| RecorderError::Io {
                        path: PathBuf::from("<PNG writer thread>"),
                        source,
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            jobs: Some(jobs),
            failures,
            writers,
        })
    }

    fn submit(&self, path: PathBuf, image: RgbaImage) -> Result<(), RecorderError> {
        self.first_failure()?;
        let jobs = self.jobs.as_ref().ok_or(RecorderError::WriterGone)?;
        jobs.send((path, image))
            .map_err(|_| RecorderError::WriterGone)
    }

    fn first_failure(&self) -> Result<(), RecorderError> {
        match self.failures.try_recv() {
            Ok(error) => Err(error),
            Err(_) => Ok(()),
        }
    }

    /// Waits until every queued PNG is written.
    fn finish(mut self) -> Result<(), RecorderError> {
        drop(self.jobs.take());
        let mut panicked = false;
        for writer in self.writers.drain(..) {
            panicked |= writer.join().is_err();
        }
        self.first_failure()?;
        if panicked {
            return Err(RecorderError::WriterGone);
        }
        Ok(())
    }
}

/// RGB without the alpha channel, which the swapchain leaves undefined; fast compression, since
/// a recording writes dozens of frames a second.
fn write_png(path: &Path, image: &RgbaImage) -> Result<(), RecorderError> {
    let rgb: Vec<u8> = image
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[red, green, blue, _]| [*red, *green, *blue])
        .collect();
    let file = File::create(path).map_err(|source| RecorderError::Io {
        path: path.to_owned(),
        source,
    })?;
    let mut writer = BufWriter::new(file);
    PngEncoder::new_with_quality(&mut writer, CompressionType::Fast, FilterType::Sub)
        .write_image(&rgb, image.width(), image.height(), ColorType::Rgb8)
        .map_err(|source| RecorderError::Encode {
            path: path.to_owned(),
            source,
        })?;
    writer.flush().map_err(|source| RecorderError::Io {
        path: path.to_owned(),
        source,
    })
}

pub struct Recorder {
    root: PathBuf,
    events: CsvFile,
    trace_columns: Vec<&'static str>,
    segment: Option<Segment>,
    segments_started: u32,
    sink: PngSink,
}

impl Recorder {
    /// Opens the recording in `root`, which [`prepare_output`] has made ready.
    pub fn start(root: PathBuf, trace_columns: Vec<&'static str>) -> Result<Self, RecorderError> {
        let events = CsvFile::create(
            root.join("input-events.csv"),
            &["monotonic_s", "wall_s", "event", "detail"],
        )?;
        Ok(Self {
            root,
            events,
            trace_columns,
            segment: None,
            segments_started: 0,
            sink: PngSink::start()?,
        })
    }

    /// Logs one applied input at replay time `time_s`.
    pub fn log_event(
        &mut self,
        time_s: f64,
        event: &str,
        detail: &str,
    ) -> Result<(), RecorderError> {
        let wall_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64());
        let (time, wall) = (format!("{time_s:.6}"), format!("{wall_s:.6}"));
        self.events
            .row([time.as_str(), wall.as_str(), event, detail])
    }

    pub fn recording(&self) -> bool {
        self.segment.is_some()
    }

    /// Opens the next segment folder; returns its name.
    pub fn start_segment(&mut self) -> Result<String, RecorderError> {
        self.segments_started += 1;
        let name = format!("seg{:02}", self.segments_started);
        let dir = self.root.join(&name);
        std::fs::create_dir(&dir).map_err(|source| RecorderError::Io {
            path: dir.clone(),
            source,
        })?;
        let frames = CsvFile::create(
            dir.join("frames.csv"),
            &["index", "time_s", "dt_s", "sim_steps"],
        )?;
        let trace_header: Vec<&str> = ["index", "time_s"]
            .into_iter()
            .chain(self.trace_columns.iter().copied())
            .collect();
        let trace = CsvFile::create(dir.join("trace.csv"), &trace_header)?;
        self.segment = Some(Segment {
            dir,
            frames,
            trace,
            next_frame: 0,
        });
        Ok(name)
    }

    pub fn stop_segment(&mut self) -> Result<(), RecorderError> {
        let Some(segment) = self.segment.take() else {
            return Ok(());
        };
        segment.frames.finish()?;
        segment.trace.finish()
    }

    /// Writes one frame of the open segment with its trace values.
    pub fn record_frame(
        &mut self,
        stamp: FrameStamp,
        trace: &[String],
        image: RgbaImage,
    ) -> Result<(), RecorderError> {
        let Some(segment) = self.segment.as_mut() else {
            return Ok(());
        };
        let index = segment.next_frame.to_string();
        let time = format!("{:.6}", stamp.time_s);
        let dt = format!("{:.6}", stamp.dt_s);
        let steps = stamp.sim_steps.to_string();
        segment
            .frames
            .row([index.as_str(), time.as_str(), dt.as_str(), steps.as_str()])?;
        segment.trace.row(
            [index.as_str(), time.as_str()]
                .into_iter()
                .chain(trace.iter().map(String::as_str)),
        )?;
        let path = segment.dir.join(format!("{:06}.png", segment.next_frame));
        segment.next_frame += 1;
        self.sink.submit(path, image)
    }

    pub fn save_screenshot(&self, name: &str, image: RgbaImage) -> Result<(), RecorderError> {
        self.sink
            .submit(self.root.join(format!("{name}.png")), image)
    }

    /// Closes every file and waits for the queued PNGs.
    pub fn finish(mut self) -> Result<(), RecorderError> {
        self.stop_segment()?;
        self.events.finish()?;
        self.sink.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutputFolderError {
    #[error("the replay output folder {0} is not empty; name a new or empty folder")]
    NotEmpty(PathBuf),
    #[error("cannot create the replay output folder {path}: {reason}")]
    Create { path: PathBuf, reason: String },
}

/// Creates `root` or checks that it is empty, so one run's files never mix with another's.
pub fn prepare_output(root: &Path) -> Result<(), OutputFolderError> {
    let create_error = |error: std::io::Error| OutputFolderError::Create {
        path: root.to_owned(),
        reason: error.to_string(),
    };
    std::fs::create_dir_all(root).map_err(create_error)?;
    let mut entries = std::fs::read_dir(root).map_err(create_error)?;
    if entries.next().is_some() {
        return Err(OutputFolderError::NotEmpty(root.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn fields_with_separators_are_quoted() {
        assert_eq!(csv_field("Root/Locomotion"), "Root/Locomotion");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("two\nlines"), "\"two\nlines\"");
    }

    #[test]
    fn the_output_folder_is_created_or_must_be_empty() {
        let temp = tempfile::tempdir().unwrap();
        let fresh = temp.path().join("run/1");
        assert_eq!(prepare_output(&fresh), Ok(()));
        assert_eq!(prepare_output(&fresh), Ok(()), "an empty folder is reused");
        std::fs::write(fresh.join("old.png"), b"x").unwrap();
        assert_eq!(
            prepare_output(&fresh),
            Err(OutputFolderError::NotEmpty(fresh))
        );
    }

    #[test]
    fn a_picture_that_cannot_be_written_fails_the_recording_when_it_finishes() {
        let temp = tempfile::tempdir().unwrap();
        let recorder = Recorder::start(temp.path().to_owned(), vec![]).unwrap();
        let image = RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 4]));
        recorder
            .save_screenshot("no_such_folder/shot", image)
            .unwrap();
        assert!(matches!(
            recorder.finish(),
            Err(RecorderError::Io { path, .. }) if path.ends_with("shot.png")
        ));
    }

    fn small_picture() -> RgbaImage {
        RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 4]))
    }

    #[test]
    fn a_failed_picture_is_reported_by_a_later_submission() {
        let temp = tempfile::tempdir().unwrap();
        let sink = PngSink::start().unwrap();
        sink.submit(temp.path().join("no_such_folder/a.png"), small_picture())
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let error = loop {
            match sink.submit(temp.path().join("later.png"), small_picture()) {
                Err(error) => break error,
                Ok(()) => assert!(
                    std::time::Instant::now() < deadline,
                    "the failure never surfaced"
                ),
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(matches!(error, RecorderError::Io { path, .. } if path.ends_with("a.png")));
        sink.finish().unwrap();
    }

    #[test]
    fn a_recording_writes_events_segments_frames_and_screenshots() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_owned();
        let mut recorder = Recorder::start(root.clone(), vec!["yaw_deg", "state"]).unwrap();
        recorder.log_event(0.5, "key_down", "KeyW").unwrap();
        assert_eq!(recorder.start_segment().unwrap(), "seg01");
        let image = RgbaImage::from_pixel(4, 2, image::Rgba([10, 20, 30, 0]));
        for (index, time_s) in [0.5, 0.52].into_iter().enumerate() {
            let stamp = FrameStamp {
                time_s,
                dt_s: 0.02,
                sim_steps: index as u32,
            };
            let trace = ["1.5".to_owned(), "Root,Idle".to_owned()];
            recorder.record_frame(stamp, &trace, image.clone()).unwrap();
        }
        recorder.stop_segment().unwrap();
        recorder.save_screenshot("still", image).unwrap();
        assert_eq!(recorder.start_segment().unwrap(), "seg02");
        recorder.finish().unwrap();

        let events = read(&root.join("input-events.csv"));
        let mut lines = events.lines();
        assert_eq!(lines.next(), Some("monotonic_s,wall_s,event,detail"));
        assert!(lines.next().unwrap().starts_with("0.500000,"));
        assert!(events.ends_with(",key_down,KeyW\n"));
        assert_eq!(
            read(&root.join("seg01/frames.csv")),
            "index,time_s,dt_s,sim_steps\n0,0.500000,0.020000,0\n1,0.520000,0.020000,1\n"
        );
        assert_eq!(
            read(&root.join("seg01/trace.csv")),
            "index,time_s,yaw_deg,state\n0,0.500000,1.5,\"Root,Idle\"\n1,0.520000,1.5,\"Root,Idle\"\n"
        );
        let frame = image::open(root.join("seg01/000001.png")).unwrap();
        assert_eq!(frame.color(), ColorType::Rgb8);
        assert_eq!(frame.to_rgb8().get_pixel(3, 1).0, [10, 20, 30]);
        assert!(root.join("still.png").is_file());
        assert_eq!(
            read(&root.join("seg02/frames.csv")),
            "index,time_s,dt_s,sim_steps\n"
        );
    }
}
