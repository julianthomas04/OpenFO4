//! A kira effect that writes the mix passing the main track to a 32-bit float stereo WAV file, to
//! compare what the engine plays with a recording of the original game.
//!
//! The audio thread never waits for the disk: it copies each block of frames into a buffer from a
//! fixed pool and queues it for a writer thread, which gives the buffer back after writing it. A
//! block that finds no free buffer or no room in the queue is dropped and counted; the count is
//! reported with the recording's end, and the gap is filled with silence so that the frame index
//! of the file stays the audio clock's (`audio::clock`) and events can be looked up in it. The
//! writer keeps the header's sizes up to date while it writes, so a recording that is cut short
//! is still readable up to its last refresh.
//!
//! The tap sits on the main track before the track's own volume and clamp, so it records the mix
//! as the tracks below made it: if the main volume ever leaves unity, the recording is not what
//! reaches the speakers. A sound an event announces is in the file from the block after the
//! event's `sample_frame`.
//!
//! No file exists before `PendingWavTap::start`, which the audio calls once the output device is
//! open: without a device nothing is created.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use kira::Frame;
use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;

const CHANNELS: u16 = 2;
const BYTES_PER_SAMPLE: u16 = 4;
const FRAME_BYTES: u64 = CHANNELS as u64 * BYTES_PER_SAMPLE as u64;
const FLOAT_FORMAT_TAG: u16 = 3;
const FMT_CHUNK_BYTES: u32 = 16;
const FACT_CHUNK_BYTES: u32 = 4;
/// `RIFF` and its size, `WAVE`, the `fmt ` and `fact` chunks and the head of the `data` chunk.
const HEADER_BYTES: usize = 56;
/// The chunks of the header that count towards the `RIFF` size, besides the data.
const RIFF_BODY_BYTES: u32 = 48;
/// What a WAV file can hold: its sizes are 32 bits.
const MAX_DATA_BYTES: u64 = u32::MAX as u64 - RIFF_BODY_BYTES as u64;
/// How many blocks can wait for the writer; also how many buffers circulate.
const POOL_BLOCKS: usize = 256;
const WRITE_BUFFER_BYTES: usize = 64 * 1024;
const SILENCE_FRAMES_PER_WRITE: usize = 4096;
static SILENCE: [u8; SILENCE_FRAMES_PER_WRITE * FRAME_BYTES as usize] =
    [0; SILENCE_FRAMES_PER_WRITE * FRAME_BYTES as usize];

#[derive(Debug, thiserror::Error)]
pub enum WavTapError {
    #[error("cannot write the audio mix recording {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("the audio mix recording {path} reached the 4 GiB limit of a WAV file and stopped")]
    TooLarge { path: PathBuf },
    #[error(
        "the sample rate of the audio changed from {from} Hz to {to} Hz while {path} was being \
         recorded; the recording after the change has the wrong pitch"
    )]
    SampleRateChanged { path: PathBuf, from: u32, to: u32 },
    #[error("cannot start the writer thread of the audio mix recording: {0}")]
    Spawn(io::Error),
    #[error("the writer thread of the audio mix recording {path} panicked")]
    WriterPanicked { path: PathBuf },
}

/// What a finished recording holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavSummary {
    pub sample_rate: u32,
    pub frames: u64,
    /// Blocks the audio thread could not queue and left out; each is a gap of silence in the
    /// recording.
    pub dropped_blocks: u64,
    pub dropped_frames: u64,
}

#[derive(Default)]
struct TapStats {
    dropped_blocks: AtomicU64,
    dropped_frames: AtomicU64,
    /// What the backend told the effect; the file's rate when no block ever arrived.
    sample_rate: AtomicU32,
}

struct Block {
    sample_rate: u32,
    /// Where the block begins in the main track's frames, counted from the first one.
    start_frame: u64,
    samples: Vec<f32>,
}

enum Message {
    Block(Block),
    Finish,
}

/// The audio thread's side: the effect itself.
struct WavTap {
    queue: Sender<Message>,
    free: Receiver<Vec<f32>>,
    recycle: Sender<Vec<f32>>,
    stats: Arc<TapStats>,
    sample_rate: u32,
    /// The frames of the track seen so far, dropped blocks included.
    rendered: u64,
}

impl WavTap {
    fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate;
        self.stats.sample_rate.store(sample_rate, Ordering::Relaxed);
    }

    fn drop_block(&self, frames: usize) {
        self.stats.dropped_blocks.fetch_add(1, Ordering::Relaxed);
        self.stats
            .dropped_frames
            .fetch_add(frames as u64, Ordering::Relaxed);
    }
}

impl Effect for WavTap {
    fn init(&mut self, sample_rate: u32, internal_buffer_size: usize) {
        self.set_sample_rate(sample_rate);
        for _ in 0..POOL_BLOCKS {
            let buffer = Vec::with_capacity(internal_buffer_size * usize::from(CHANNELS));
            if self.recycle.try_send(buffer).is_err() {
                break;
            }
        }
    }

    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        self.set_sample_rate(sample_rate);
    }

    fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
        let start_frame = self.rendered;
        self.rendered += input.len() as u64;
        let Ok(mut samples) = self.free.try_recv() else {
            self.drop_block(input.len());
            return;
        };
        samples.clear();
        samples.extend(input.iter().flat_map(|frame| [frame.left, frame.right]));
        let block = Block {
            sample_rate: self.sample_rate,
            start_frame,
            samples,
        };
        match self.queue.try_send(Message::Block(block)) {
            Err(TrySendError::Full(Message::Block(block))) => {
                self.drop_block(input.len());
                // A full pool means a full queue too, so the buffer always finds room.
                let _ = self.recycle.try_send(block.samples);
            }
            // The recording has ended: its handle finished it, or the writer failed, which the
            // handle reports.
            Ok(()) | Err(TrySendError::Disconnected(_) | TrySendError::Full(Message::Finish)) => {}
        }
    }
}

pub struct WavTapBuilder(WavTap);

impl EffectBuilder for WavTapBuilder {
    type Handle = ();

    fn build(self) -> (Box<dyn Effect>, Self::Handle) {
        (Box::new(self.0), ())
    }
}

/// A recording whose effect is on the track but whose file does not exist yet.
pub struct PendingWavTap {
    path: PathBuf,
    incoming: Receiver<Message>,
    queue: Sender<Message>,
    recycle: Sender<Vec<f32>>,
    stats: Arc<TapStats>,
    max_data_bytes: u64,
}

/// The effect to put on the main track and the recording it feeds. The blocks it sees wait in
/// the queue until `PendingWavTap::start`.
pub fn create(path: &Path) -> (WavTapBuilder, PendingWavTap) {
    let (queue, incoming) = bounded(POOL_BLOCKS + 1);
    let (recycle, free) = bounded(POOL_BLOCKS);
    let stats = Arc::new(TapStats::default());
    let tap = WavTap {
        queue: queue.clone(),
        free,
        recycle: recycle.clone(),
        stats: stats.clone(),
        sample_rate: 0,
        rendered: 0,
    };
    let pending = PendingWavTap {
        path: path.to_path_buf(),
        incoming,
        queue,
        recycle,
        stats,
        max_data_bytes: MAX_DATA_BYTES,
    };
    (WavTapBuilder(tap), pending)
}

impl PendingWavTap {
    /// A smaller limit than the WAV format's, for tests of the limit.
    #[cfg(test)]
    fn with_data_limit(mut self, max_data_bytes: u64) -> Self {
        self.max_data_bytes = max_data_bytes;
        self
    }

    /// Creates the file and starts the writer thread.
    pub fn start(self) -> Result<WavTapHandle, WavTapError> {
        let mut output = WavFile::create(&self.path, self.max_data_bytes)?;
        let writer = std::thread::Builder::new()
            .name("audio-mix-recording".to_string())
            .spawn({
                let stats = self.stats.clone();
                let (incoming, recycle) = (self.incoming, self.recycle);
                move || write_blocks(&mut output, &incoming, &recycle, &stats)
            })
            .map_err(WavTapError::Spawn)?;
        Ok(WavTapHandle {
            path: self.path,
            queue: self.queue,
            writer: Some(writer),
        })
    }
}

/// The main thread's side: ends the recording and reports how it went. Dropping it ends the
/// recording too, and logs a problem instead of returning it.
pub struct WavTapHandle {
    path: PathBuf,
    queue: Sender<Message>,
    writer: Option<JoinHandle<Result<WavSummary, WavTapError>>>,
}

impl WavTapHandle {
    /// Writes what is queued, finalizes the file and reports.
    pub fn finish(mut self) -> Result<WavSummary, WavTapError> {
        self.end()
            .expect("a handle that has not ended its recording still has its writer")
    }

    /// `None` when the recording has ended already.
    fn end(&mut self) -> Option<Result<WavSummary, WavTapError>> {
        let writer = self.writer.take()?;
        // The queue is gone when the writer failed; its result says why.
        let _ = self.queue.send(Message::Finish);
        Some(writer.join().unwrap_or_else(|_| {
            Err(WavTapError::WriterPanicked {
                path: self.path.clone(),
            })
        }))
    }
}

impl Drop for WavTapHandle {
    fn drop(&mut self) {
        match self.end() {
            Some(Ok(summary)) => report_drops(&self.path, &summary),
            Some(Err(error)) => tracing::error!("{error}"),
            None => {}
        }
    }
}

fn report_drops(path: &Path, summary: &WavSummary) {
    if summary.dropped_blocks > 0 {
        tracing::error!(
            "the audio mix recording {} lost {} blocks ({} frames) because the disk was too slow",
            path.display(),
            summary.dropped_blocks,
            summary.dropped_frames
        );
    }
}

/// The WAV file with its running count.
struct WavFile {
    path: PathBuf,
    writer: BufWriter<File>,
    max_data_bytes: u64,
    sample_rate: u32,
    frames: u64,
    frames_at_refresh: u64,
}

impl WavFile {
    fn create(path: &Path, max_data_bytes: u64) -> Result<Self, WavTapError> {
        let io_error = |source| WavTapError::Io {
            path: path.to_path_buf(),
            source,
        };
        let file = File::create(path).map_err(io_error)?;
        let mut writer = BufWriter::with_capacity(WRITE_BUFFER_BYTES, file);
        writer
            .write_all(&header(0, 0))
            .and_then(|()| writer.flush())
            .map_err(io_error)?;
        Ok(Self {
            path: path.to_path_buf(),
            writer,
            max_data_bytes,
            sample_rate: 0,
            frames: 0,
            frames_at_refresh: 0,
        })
    }

    fn io(&self, source: io::Error) -> WavTapError {
        WavTapError::Io {
            path: self.path.clone(),
            source,
        }
    }

    fn write_block(&mut self, block: &Block) -> Result<(), WavTapError> {
        if self.sample_rate == 0 {
            self.sample_rate = block.sample_rate;
        } else if block.sample_rate != self.sample_rate {
            return Err(WavTapError::SampleRateChanged {
                path: self.path.clone(),
                from: self.sample_rate,
                to: block.sample_rate,
            });
        }
        self.write_silence(block.start_frame.saturating_sub(self.frames))?;
        let frames = (block.samples.len() / usize::from(CHANNELS)) as u64;
        self.reserve(frames)?;
        for sample in &block.samples {
            self.writer
                .write_all(&sample.to_le_bytes())
                .map_err(|source| self.io(source))?;
        }
        self.advance(frames)
    }

    /// Fills the frames of blocks that were dropped.
    fn write_silence(&mut self, mut frames: u64) -> Result<(), WavTapError> {
        while frames > 0 {
            let chunk = frames.min(SILENCE_FRAMES_PER_WRITE as u64);
            self.reserve(chunk)?;
            self.writer
                .write_all(&SILENCE[..(chunk * FRAME_BYTES) as usize])
                .map_err(|source| self.io(source))?;
            self.advance(chunk)?;
            frames -= chunk;
        }
        Ok(())
    }

    fn reserve(&self, frames: u64) -> Result<(), WavTapError> {
        if (self.frames + frames) * FRAME_BYTES > self.max_data_bytes {
            return Err(WavTapError::TooLarge {
                path: self.path.clone(),
            });
        }
        Ok(())
    }

    fn advance(&mut self, frames: u64) -> Result<(), WavTapError> {
        self.frames += frames;
        if self.frames - self.frames_at_refresh >= u64::from(self.sample_rate) {
            self.refresh_header()?;
        }
        Ok(())
    }

    /// Rewrites the header with the frames written so far.
    fn refresh_header(&mut self) -> Result<(), WavTapError> {
        let header = header(self.sample_rate, self.frames);
        self.writer
            .flush()
            .and_then(|()| self.writer.seek(SeekFrom::Start(0)))
            .and_then(|_| self.writer.write_all(&header))
            .and_then(|()| self.writer.flush())
            .and_then(|()| self.writer.seek(SeekFrom::End(0)))
            .map_err(|source| self.io(source))?;
        self.frames_at_refresh = self.frames;
        Ok(())
    }
}

/// Writes the blocks that arrive until the finish message or the end of the queue. A failure is
/// logged once and returned at the end; the writer then reads on without writing, so the audio
/// thread is never held up. The header is finalized after a failure too, so that what was written
/// stays readable.
fn write_blocks(
    output: &mut WavFile,
    incoming: &Receiver<Message>,
    recycle: &Sender<Vec<f32>>,
    stats: &TapStats,
) -> Result<WavSummary, WavTapError> {
    let mut failure = None;
    while let Ok(Message::Block(block)) = incoming.recv() {
        if failure.is_none()
            && let Err(error) = output.write_block(&block)
        {
            tracing::error!("{error}");
            failure = Some(error);
        }
        // The pool has room for every buffer, so this cannot find it full.
        let _ = recycle.try_send(block.samples);
    }
    if output.sample_rate == 0 {
        output.sample_rate = stats.sample_rate.load(Ordering::Relaxed);
    }
    if let Err(error) = output.refresh_header() {
        failure.get_or_insert(error);
    }
    failure.map_or_else(
        || {
            Ok(WavSummary {
                sample_rate: output.sample_rate,
                frames: output.frames,
                dropped_blocks: stats.dropped_blocks.load(Ordering::Relaxed),
                dropped_frames: stats.dropped_frames.load(Ordering::Relaxed),
            })
        },
        Err,
    )
}

fn header(sample_rate: u32, frames: u64) -> [u8; HEADER_BYTES] {
    let data_bytes = u32::try_from(frames * FRAME_BYTES).unwrap_or(u32::MAX);
    let mut bytes = Vec::with_capacity(HEADER_BYTES);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(RIFF_BODY_BYTES + data_bytes).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&FMT_CHUNK_BYTES.to_le_bytes());
    bytes.extend_from_slice(&FLOAT_FORMAT_TAG.to_le_bytes());
    bytes.extend_from_slice(&CHANNELS.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * FRAME_BYTES as u32).to_le_bytes());
    bytes.extend_from_slice(&(FRAME_BYTES as u16).to_le_bytes());
    bytes.extend_from_slice(&(BYTES_PER_SAMPLE * 8).to_le_bytes());
    bytes.extend_from_slice(b"fact");
    bytes.extend_from_slice(&FACT_CHUNK_BYTES.to_le_bytes());
    bytes.extend_from_slice(&u32::try_from(frames).unwrap_or(u32::MAX).to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    bytes
        .try_into()
        .expect("the header chunks add up to HEADER_BYTES")
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use kira::backend::mock::{MockBackend, MockBackendSettings};
    use kira::sound::static_sound::StaticSoundData;
    use kira::track::MainTrackBuilder;
    use kira::{AudioManager, AudioManagerSettings};

    use super::*;
    use crate::audio::test_support::{SAMPLE_RATE, render_manager_buffer, sine_flac, wait_until};

    const BUFFER_FRAMES: usize = 128;
    const SINE_SAMPLES: u32 = 8000;

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    fn manager_with(tap: WavTapBuilder) -> AudioManager<MockBackend> {
        let settings = AudioManagerSettings {
            backend_settings: MockBackendSettings {
                sample_rate: SAMPLE_RATE,
            },
            main_track_builder: MainTrackBuilder::new().with_effect(tap),
            ..AudioManagerSettings::default()
        };
        AudioManager::new(settings).unwrap()
    }

    fn recording_manager(path: &Path) -> (AudioManager<MockBackend>, WavTapHandle) {
        let (tap, pending) = create(path);
        (manager_with(tap), pending.start().unwrap())
    }

    fn play_sine(manager: &mut AudioManager<MockBackend>) {
        let sine = sine_flac(SAMPLE_RATE, SINE_SAMPLES);
        manager
            .play(StaticSoundData::from_cursor(Cursor::new(sine)).unwrap())
            .unwrap();
    }

    fn render_buffers(manager: &mut AudioManager<MockBackend>, buffers: usize) {
        for _ in 0..buffers {
            render_manager_buffer(manager);
        }
    }

    fn samples_of(bytes: &[u8]) -> Vec<f32> {
        let (samples, rest) = bytes[HEADER_BYTES..].as_chunks::<4>();
        assert!(rest.is_empty(), "the data ends in the middle of a sample");
        samples
            .iter()
            .map(|sample| f32::from_le_bytes(*sample))
            .collect()
    }

    #[test]
    fn the_header_describes_32_bit_float_stereo_at_the_given_rate_and_length() {
        let bytes = header(48_000, 1000);

        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32_at(&bytes, 4), 48 + 8000);
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u32_at(&bytes, 16), 16);
        assert_eq!(u16_at(&bytes, 20), 3);
        assert_eq!(u16_at(&bytes, 22), 2);
        assert_eq!(u32_at(&bytes, 24), 48_000);
        assert_eq!(u32_at(&bytes, 28), 48_000 * 8);
        assert_eq!(u16_at(&bytes, 32), 8);
        assert_eq!(u16_at(&bytes, 34), 32);
        assert_eq!(&bytes[36..40], b"fact");
        assert_eq!(u32_at(&bytes, 44), 1000);
        assert_eq!(&bytes[48..52], b"data");
        assert_eq!(u32_at(&bytes, 52), 8000);
    }

    #[test]
    fn a_rendered_sine_is_written_with_the_backends_rate_and_every_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (mut manager, handle) = recording_manager(&path);
        play_sine(&mut manager);
        let buffers = 40;

        render_buffers(&mut manager, buffers);
        let summary = handle.finish().unwrap();

        let frames = buffers * BUFFER_FRAMES;
        assert_eq!(
            summary,
            WavSummary {
                sample_rate: SAMPLE_RATE,
                frames: frames as u64,
                dropped_blocks: 0,
                dropped_frames: 0
            }
        );
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(u32_at(&bytes, 24), SAMPLE_RATE);
        assert_eq!(u32_at(&bytes, 52) as usize, frames * 8);
        assert_eq!(u32_at(&bytes, 4) as usize, bytes.len() - 8);
        let samples = samples_of(&bytes);
        assert_eq!(samples.len(), frames * 2);
        let peak = samples.iter().copied().fold(0.0_f32, f32::max);
        assert!((0.55..0.65).contains(&peak), "peak {peak}");
        assert!(
            samples
                .as_chunks::<2>()
                .0
                .iter()
                .all(|[left, right]| left.to_bits() == right.to_bits()),
            "a mono sound is not the same on both channels"
        );
    }

    #[test]
    fn silence_is_recorded_as_silence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (mut manager, handle) = recording_manager(&path);

        render_buffers(&mut manager, 4);
        handle.finish().unwrap();

        let samples = samples_of(&std::fs::read(&path).unwrap());
        assert_eq!(samples.len(), 4 * BUFFER_FRAMES * 2);
        assert!(samples.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn a_recording_without_any_block_has_no_frames_and_the_backends_rate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (_manager, handle) = recording_manager(&path);

        let summary = handle.finish().unwrap();

        assert_eq!((summary.frames, summary.sample_rate), (0, SAMPLE_RATE));
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), HEADER_BYTES);
        assert_eq!(u32_at(&bytes, 24), SAMPLE_RATE);
        assert_eq!(u32_at(&bytes, 52), 0);
    }

    #[test]
    fn a_recording_that_is_still_running_has_a_readable_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (mut manager, handle) = recording_manager(&path);
        play_sine(&mut manager);
        let buffers = 2 * SAMPLE_RATE as usize / BUFFER_FRAMES;

        render_buffers(&mut manager, buffers);

        wait_until("the header to be refreshed", || {
            let bytes = std::fs::read(&path).unwrap();
            u32_at(&bytes, 52) as usize >= SAMPLE_RATE as usize * 8
        });
        handle.finish().unwrap();
    }

    #[test]
    fn a_recording_dropped_without_finishing_is_finalised() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (mut manager, handle) = recording_manager(&path);
        render_buffers(&mut manager, 3);

        drop(handle);

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(u32_at(&bytes, 52) as usize, 3 * BUFFER_FRAMES * 8);
    }

    #[test]
    fn nothing_is_created_before_the_recording_starts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");

        let (tap, pending) = create(&path);
        let mut manager = manager_with(tap);
        render_buffers(&mut manager, 2);
        assert!(!path.exists());

        let handle = pending.start().unwrap();
        let summary = handle.finish().unwrap();
        assert_eq!(summary.frames, (2 * BUFFER_FRAMES) as u64);
    }

    #[test]
    fn blocks_that_find_no_free_buffer_are_dropped_and_counted_without_waiting() {
        let (queue, incoming) = bounded(POOL_BLOCKS + 1);
        let (recycle, free) = bounded(POOL_BLOCKS);
        let stats = Arc::new(TapStats::default());
        let mut tap = WavTap {
            queue,
            free,
            recycle,
            stats: stats.clone(),
            sample_rate: 0,
            rendered: 0,
        };
        tap.init(SAMPLE_RATE, BUFFER_FRAMES);
        let mut frames = [Frame::ZERO; BUFFER_FRAMES];
        let info = kira::info::MockInfoBuilder::new().build();
        let extra = 10;

        for _ in 0..POOL_BLOCKS + extra {
            tap.process(&mut frames, 1.0 / f64::from(SAMPLE_RATE), &info);
        }

        assert_eq!(incoming.len(), POOL_BLOCKS);
        assert_eq!(stats.dropped_blocks.load(Ordering::Relaxed), extra as u64);
        assert_eq!(
            stats.dropped_frames.load(Ordering::Relaxed),
            (extra * BUFFER_FRAMES) as u64
        );
    }

    #[test]
    fn a_block_the_audio_thread_drops_is_a_gap_of_silence_in_the_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (builder, pending) = create(&path);
        let mut tap = builder.0;
        tap.init(SAMPLE_RATE, BUFFER_FRAMES);
        let info = kira::info::MockInfoBuilder::new().build();
        let dt = 1.0 / f64::from(SAMPLE_RATE);
        let block = |tap: &mut WavTap, value: f32| {
            let mut frames = [Frame::from_mono(value); BUFFER_FRAMES];
            tap.process(&mut frames, dt, &info);
        };

        block(&mut tap, 1.0);
        let pool: Vec<_> = std::iter::from_fn(|| tap.free.try_recv().ok()).collect();
        block(&mut tap, 2.0);
        tap.recycle.try_send(Vec::new()).unwrap();
        block(&mut tap, 3.0);
        let summary = pending.start().unwrap().finish().unwrap();
        drop(pool);

        assert_eq!(
            (
                summary.frames,
                summary.dropped_blocks,
                summary.dropped_frames
            ),
            (3 * BUFFER_FRAMES as u64, 1, BUFFER_FRAMES as u64)
        );
        let samples = samples_of(&std::fs::read(&path).unwrap());
        let block_samples = BUFFER_FRAMES * 2;
        assert!(
            samples[..block_samples]
                .iter()
                .all(|s| s.to_bits() == 1.0_f32.to_bits())
        );
        assert!(
            samples[block_samples..2 * block_samples]
                .iter()
                .all(|s| *s == 0.0)
        );
        assert!(
            samples[2 * block_samples..]
                .iter()
                .all(|s| s.to_bits() == 3.0_f32.to_bits())
        );
    }

    #[test]
    fn the_frames_of_dropped_blocks_are_filled_with_silence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let mut file = WavFile::create(&path, MAX_DATA_BYTES).unwrap();
        let block = |start_frame, value| Block {
            sample_rate: SAMPLE_RATE,
            start_frame,
            samples: vec![value; 4],
        };

        file.write_block(&block(0, 1.0)).unwrap();
        file.write_block(&block(5, 2.0)).unwrap();
        file.refresh_header().unwrap();

        assert_eq!(file.frames, 7);
        let samples = samples_of(&std::fs::read(&path).unwrap());
        assert_eq!(
            samples,
            [
                1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 2.0, 2.0, 2.0
            ]
        );
    }

    #[test]
    fn a_file_that_cannot_be_created_is_an_error_naming_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("mix.wav");

        let error = create(&path).1.start().err().unwrap();

        assert!(
            matches!(&error, WavTapError::Io { path: named, .. } if *named == path),
            "{error}"
        );
    }

    #[test]
    fn a_change_of_sample_rate_is_reported_and_what_was_written_stays_readable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (mut manager, handle) = recording_manager(&path);
        render_buffers(&mut manager, 2);

        manager.backend_mut().set_sample_rate(SAMPLE_RATE * 2);
        render_buffers(&mut manager, 2);

        let error = handle.finish().unwrap_err();
        assert!(
            matches!(
                error,
                WavTapError::SampleRateChanged { from, to, .. }
                    if from == SAMPLE_RATE && to == SAMPLE_RATE * 2
            ),
            "{error}"
        );
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(u32_at(&bytes, 52) as usize, 2 * BUFFER_FRAMES * 8);
    }

    #[test]
    fn a_recording_over_the_size_limit_stops_with_an_error_and_a_valid_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (tap, pending) = create(&path);
        let mut manager = manager_with(tap);
        let handle = pending
            .with_data_limit((4 * BUFFER_FRAMES) as u64 * FRAME_BYTES)
            .start()
            .unwrap();

        render_buffers(&mut manager, 10);

        let error = handle.finish().unwrap_err();
        assert!(matches!(error, WavTapError::TooLarge { .. }), "{error}");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(u32_at(&bytes, 52) as usize, 4 * BUFFER_FRAMES * 8);
        assert_eq!(bytes.len(), HEADER_BYTES + 4 * BUFFER_FRAMES * 8);
    }
}
