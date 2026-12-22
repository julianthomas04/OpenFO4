//! A kira effect that writes the mix passing the main track to a 32-bit float stereo WAV file, to
//! compare what the engine plays with a recording of the original game.
//!
//! The audio thread never waits for the disk: it copies each block of frames into a buffer from a
//! fixed pool and queues it for a writer thread, which gives the buffer back after writing it. The
//! pool holds `POOL_SECONDS` of audio, so the writer may stall that long before a block finds no
//! free buffer. Such a block is dropped and counted, and the writer fills its frames with silence
//! so that the frame index of the file stays the audio clock's (`audio::clock`) and events can be
//! looked up in it. Each stretch of silence is a gap: it is reported to the event sink as an
//! `audio.gap` record and, with the others, in one error when the recording ends. The writer keeps
//! the header's sizes up to date while it writes, so a recording that is cut short is still
//! readable up to its last refresh.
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
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use kira::Frame;
use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;

use super::events::{AudioEventRecorder, AudioGap};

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
/// How long the writer thread may stall without the recording losing audio. The first run on a
/// real device measured stalls of up to 2.3 s while the machine was fully loaded, so this leaves
/// an order of magnitude of margin. It costs about 14 MB at 48 kHz.
const POOL_SECONDS: u64 = 30;
/// Chunks of a device callback are up to the internal buffer size, and the last of a callback is
/// shorter (the first run averaged 120 of 128 frames). The pool has a quarter more buffers than
/// full-size chunks would need, which keeps `POOL_SECONDS` for chunks down to 80 % of full size.
const POOL_SHORT_CHUNK_MARGIN: (u64, u64) = (5, 4);
const WRITE_BUFFER_BYTES: usize = 64 * 1024;
const SILENCE_FRAMES_PER_WRITE: usize = 4096;
static SILENCE: [u8; SILENCE_FRAMES_PER_WRITE * FRAME_BYTES as usize] =
    [0; SILENCE_FRAMES_PER_WRITE * FRAME_BYTES as usize];
/// How many gaps the error at the end of a recording names.
const GAPS_NAMED: usize = 5;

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
    #[error("the audio mix recording {path} cannot start: the audio never set the recording up")]
    NotSetUp { path: PathBuf },
}

/// The gaps of a recording.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gaps {
    pub count: u64,
    pub frames: u64,
    /// The first few, in order.
    pub first: Vec<AudioGap>,
}

impl Gaps {
    fn add(&mut self, gap: AudioGap) {
        self.count += 1;
        self.frames += gap.frames;
        if self.first.len() < GAPS_NAMED {
            self.first.push(gap);
        }
    }
}

/// What a finished recording holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavSummary {
    pub sample_rate: u32,
    pub frames: u64,
    /// Blocks the audio thread could not queue and left out.
    pub dropped_blocks: u64,
    pub dropped_frames: u64,
    /// The silence the recording holds in place of what it did not capture.
    pub gaps: Gaps,
}

#[derive(Default)]
struct TapStats {
    dropped_blocks: AtomicU64,
    dropped_frames: AtomicU64,
    /// The frames of the track seen so far, dropped blocks included; the length the recording has
    /// to reach.
    rendered: AtomicU64,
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

/// How many buffers circulate for a backend: `POOL_SECONDS` of chunks of `buffer_frames`.
fn pool_blocks(sample_rate: u32, buffer_frames: usize) -> usize {
    let (margin_numerator, margin_denominator) = POOL_SHORT_CHUNK_MARGIN;
    let frames = POOL_SECONDS * u64::from(sample_rate);
    let blocks =
        frames.div_ceil(buffer_frames.max(1) as u64) * margin_numerator / margin_denominator;
    usize::try_from(blocks).unwrap_or(usize::MAX)
}

/// The audio thread's ends of the pool and the queue.
struct AudioSide {
    queue: Sender<Message>,
    free: Receiver<Vec<f32>>,
    recycle: Sender<Vec<f32>>,
}

/// The writer's and the handle's ends of the same pool and queue.
struct WriterSide {
    incoming: Receiver<Message>,
    queue: Sender<Message>,
    recycle: Sender<Vec<f32>>,
}

/// Where the effect leaves the writer's ends: the pool is sized once the backend's rate is known,
/// which is after the recording was asked for and before its file is created.
type Handoff = Arc<Mutex<Option<WriterSide>>>;

/// The audio thread's side: the effect itself.
struct WavTap {
    audio_side: Option<AudioSide>,
    handoff: Handoff,
    stats: Arc<TapStats>,
    sample_rate: u32,
    /// The frames of the track seen so far, dropped blocks included.
    rendered: u64,
}

struct Dropped;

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

    fn queue_block(&self, input: &[Frame], start_frame: u64) -> Result<(), Dropped> {
        let audio_side = self.audio_side.as_ref().ok_or(Dropped)?;
        let mut samples = audio_side.free.try_recv().map_err(|_| Dropped)?;
        samples.clear();
        samples.extend(input.iter().flat_map(|frame| [frame.left, frame.right]));
        let block = Block {
            sample_rate: self.sample_rate,
            start_frame,
            samples,
        };
        match audio_side.queue.try_send(Message::Block(block)) {
            Err(TrySendError::Full(Message::Block(block))) => {
                // A full pool means a full queue too, so the buffer always finds room.
                let _ = audio_side.recycle.try_send(block.samples);
                Err(Dropped)
            }
            // The recording has ended: its handle finished it, or the writer failed, which the
            // handle reports.
            Ok(()) | Err(TrySendError::Disconnected(_)) => Ok(()),
            Err(TrySendError::Full(Message::Finish)) => {
                unreachable!("only a block is sent here, and a full queue returns it")
            }
        }
    }
}

impl Effect for WavTap {
    fn init(&mut self, sample_rate: u32, internal_buffer_size: usize) {
        self.set_sample_rate(sample_rate);
        let blocks = pool_blocks(sample_rate, internal_buffer_size);
        let (queue, incoming) = bounded(blocks + 1);
        let (recycle, free) = bounded(blocks);
        for _ in 0..blocks {
            let buffer = Vec::with_capacity(internal_buffer_size * usize::from(CHANNELS));
            let _ = recycle.try_send(buffer);
        }
        self.audio_side = Some(AudioSide {
            queue: queue.clone(),
            free,
            recycle: recycle.clone(),
        });
        *self.handoff.lock().unwrap_or_else(PoisonError::into_inner) = Some(WriterSide {
            incoming,
            queue,
            recycle,
        });
    }

    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        self.set_sample_rate(sample_rate);
    }

    fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
        let start_frame = self.rendered;
        self.rendered += input.len() as u64;
        if self.queue_block(input, start_frame).is_err() {
            self.drop_block(input.len());
        }
        self.stats.rendered.store(self.rendered, Ordering::Relaxed);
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
    handoff: Handoff,
    stats: Arc<TapStats>,
    max_data_bytes: u64,
}

/// The effect to put on the main track and the recording it feeds. The blocks it sees wait in
/// the queue until `PendingWavTap::start`.
pub fn create(path: &Path) -> (WavTapBuilder, PendingWavTap) {
    let handoff = Handoff::default();
    let stats = Arc::new(TapStats::default());
    let tap = WavTap {
        audio_side: None,
        handoff: handoff.clone(),
        stats: stats.clone(),
        sample_rate: 0,
        rendered: 0,
    };
    let pending = PendingWavTap {
        path: path.to_path_buf(),
        handoff,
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

    /// Creates the file and starts the writer thread, which reports the gaps it fills to
    /// `events`. The effect has to have been set up by the backend: that is what sizes the pool.
    pub fn start(self, events: AudioEventRecorder) -> Result<WavTapHandle, WavTapError> {
        let writer_side = self
            .handoff
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or_else(|| WavTapError::NotSetUp {
                path: self.path.clone(),
            })?;
        let mut output = WavFile::create(&self.path, self.max_data_bytes)?;
        let writer = std::thread::Builder::new()
            .name("audio-mix-recording".to_string())
            .spawn({
                let stats = self.stats.clone();
                let (incoming, recycle) = (writer_side.incoming, writer_side.recycle);
                move || write_blocks(&mut output, &incoming, &recycle, &stats, &events)
            })
            .map_err(WavTapError::Spawn)?;
        Ok(WavTapHandle {
            path: self.path,
            queue: writer_side.queue,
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
            Some(Ok(summary)) => report_gaps(&self.path, &summary),
            Some(Err(error)) => tracing::error!("{error}"),
            None => {}
        }
    }
}

/// The text of the error that ends a recording with gaps; what is known, not why.
fn gaps_message(path: &Path, summary: &WavSummary) -> String {
    let first: Vec<String> = summary
        .gaps
        .first
        .iter()
        .map(|gap| format!("{} (+{})", gap.sample_frame, gap.frames))
        .collect();
    if summary.gaps.count == 0 {
        return format!(
            "the writer of the audio mix recording {} fell behind by {} blocks, but all of them \
             were dropped after the recording had ended: the file has no gap",
            path.display(),
            summary.dropped_blocks
        );
    }
    format!(
        "the writer of the audio mix recording {} fell behind by {} blocks: the recording holds \
         silence in {} gaps, {} frames in all, the first at frame (+length) {}",
        path.display(),
        summary.dropped_blocks,
        summary.gaps.count,
        summary.gaps.frames,
        first.join(", ")
    )
}

fn report_gaps(path: &Path, summary: &WavSummary) {
    if summary.gaps.count > 0 || summary.dropped_blocks > 0 {
        tracing::error!("{}", gaps_message(path, summary));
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

    /// Writes the block, after the silence that fills the gap in front of it if there is one.
    fn write_block(&mut self, block: &Block) -> Result<Option<AudioGap>, WavTapError> {
        if self.sample_rate == 0 {
            self.sample_rate = block.sample_rate;
        } else if block.sample_rate != self.sample_rate {
            return Err(WavTapError::SampleRateChanged {
                path: self.path.clone(),
                from: self.sample_rate,
                to: block.sample_rate,
            });
        }
        let gap = self.fill_up_to(block.start_frame)?;
        let frames = (block.samples.len() / usize::from(CHANNELS)) as u64;
        self.reserve(frames)?;
        for sample in &block.samples {
            self.writer
                .write_all(&sample.to_le_bytes())
                .map_err(|source| self.io(source))?;
        }
        self.advance(frames)?;
        Ok(gap)
    }

    /// Fills the frames of blocks that were dropped, up to `frame`, and returns the gap.
    fn fill_up_to(&mut self, frame: u64) -> Result<Option<AudioGap>, WavTapError> {
        let gap = AudioGap {
            sample_frame: self.frames,
            frames: frame.saturating_sub(self.frames),
        };
        self.write_silence(gap.frames)?;
        Ok((gap.frames > 0).then_some(gap))
    }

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

/// Writes the blocks that arrive until the finish message or the end of the queue, then pads the
/// recording up to the frames the audio rendered. A failure is logged once and returned at the
/// end; the writer then reads on without writing, so the audio thread is never held up. The
/// header is finalized after a failure too, so that what was written stays readable.
fn write_blocks(
    output: &mut WavFile,
    incoming: &Receiver<Message>,
    recycle: &Sender<Vec<f32>>,
    stats: &TapStats,
    events: &AudioEventRecorder,
) -> Result<WavSummary, WavTapError> {
    let mut gaps = Gaps::default();
    let mut note_gap = |gap: Option<AudioGap>| {
        if let Some(gap) = gap {
            gaps.add(gap);
            events.record_gap(gap);
        }
    };
    let mut failure = None;
    while let Ok(Message::Block(block)) = incoming.recv() {
        if failure.is_none() {
            match output.write_block(&block) {
                Ok(gap) => note_gap(gap),
                Err(error) => {
                    tracing::error!("{error}");
                    failure = Some(error);
                }
            }
        }
        // The pool has room for every buffer, so this cannot find it full.
        let _ = recycle.try_send(block.samples);
    }
    if failure.is_none() {
        match output.fill_up_to(stats.rendered.load(Ordering::Relaxed)) {
            Ok(gap) => note_gap(gap),
            Err(error) => failure = Some(error),
        }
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
                gaps,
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
    use crate::audio::test_support::{
        SAMPLE_RATE, memory_sink, render_manager_buffer, sine_flac, wait_until,
    };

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
        (
            manager_with(tap),
            pending.start(AudioEventRecorder::default()).unwrap(),
        )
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
                dropped_frames: 0,
                gaps: Gaps::default()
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

        let handle = pending.start(AudioEventRecorder::default()).unwrap();
        let summary = handle.finish().unwrap();
        assert_eq!(summary.frames, (2 * BUFFER_FRAMES) as u64);
    }

    fn tap_of(path: &Path) -> (WavTap, PendingWavTap) {
        let (builder, pending) = create(path);
        let mut tap = builder.0;
        tap.init(SAMPLE_RATE, BUFFER_FRAMES);
        (tap, pending)
    }

    fn process_block(tap: &mut WavTap, value: f32) {
        let info = kira::info::MockInfoBuilder::new().build();
        let mut frames = [Frame::from_mono(value); BUFFER_FRAMES];
        tap.process(&mut frames, 1.0 / f64::from(SAMPLE_RATE), &info);
    }

    fn is_silent(samples: &[f32]) -> bool {
        samples.iter().all(|sample| sample.to_bits() == 0)
    }

    #[test]
    fn the_pool_holds_thirty_seconds_of_audio() {
        assert_eq!(pool_blocks(48_000, 128), 14_062);
    }

    #[test]
    fn blocks_that_find_no_free_buffer_are_dropped_and_counted_without_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let (mut tap, _pending) = tap_of(&dir.path().join("mix.wav"));
        let pool = pool_blocks(SAMPLE_RATE, BUFFER_FRAMES);
        let extra = 10;

        for _ in 0..pool + extra {
            process_block(&mut tap, 0.5);
        }

        let stats = &tap.stats;
        assert_eq!(stats.dropped_blocks.load(Ordering::Relaxed), extra as u64);
        assert_eq!(
            stats.dropped_frames.load(Ordering::Relaxed),
            (extra * BUFFER_FRAMES) as u64
        );
        assert_eq!(
            stats.rendered.load(Ordering::Relaxed),
            ((pool + extra) * BUFFER_FRAMES) as u64
        );
    }

    #[test]
    fn a_stall_of_the_writer_longer_than_the_old_pool_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (tap, pending) = create(&path);
        let mut manager = manager_with(tap);
        let (sink, recorded) = memory_sink();
        let stalled_blocks = 4 * 256;
        assert!(stalled_blocks < pool_blocks(SAMPLE_RATE, BUFFER_FRAMES));

        render_buffers(&mut manager, stalled_blocks);
        let handle = pending
            .start(AudioEventRecorder::new(
                Box::new(sink),
                crate::audio::clock::AudioClock::started(SAMPLE_RATE),
            ))
            .unwrap();
        let summary = handle.finish().unwrap();

        assert_eq!(summary.frames, (stalled_blocks * BUFFER_FRAMES) as u64);
        assert_eq!((summary.dropped_blocks, summary.gaps), (0, Gaps::default()));
        assert_eq!(recorded.gaps(), Vec::<AudioGap>::new());
    }

    #[test]
    fn a_stall_beyond_the_pool_is_a_recorded_gap_of_silence_to_the_end_of_the_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (tap, pending) = create(&path);
        let mut manager = manager_with(tap);
        play_sine(&mut manager);
        let (sink, recorded) = memory_sink();
        let pool = pool_blocks(SAMPLE_RATE, BUFFER_FRAMES);
        let lost = 7;

        render_buffers(&mut manager, pool + lost);
        let handle = pending
            .start(AudioEventRecorder::new(
                Box::new(sink),
                crate::audio::clock::AudioClock::started(SAMPLE_RATE),
            ))
            .unwrap();
        let summary = handle.finish().unwrap();

        let gap = AudioGap {
            sample_frame: (pool * BUFFER_FRAMES) as u64,
            frames: (lost * BUFFER_FRAMES) as u64,
        };
        assert_eq!(recorded.gaps(), [gap]);
        assert_eq!(
            summary.gaps,
            Gaps {
                count: 1,
                frames: gap.frames,
                first: vec![gap]
            }
        );
        assert_eq!(summary.frames, ((pool + lost) * BUFFER_FRAMES) as u64);
        let samples = samples_of(&std::fs::read(&path).unwrap());
        assert_eq!(samples.len(), (pool + lost) * BUFFER_FRAMES * 2);
        assert!(is_silent(&samples[pool * BUFFER_FRAMES * 2..]));
    }

    #[test]
    fn a_block_the_audio_thread_drops_is_a_gap_of_silence_in_the_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (mut tap, pending) = tap_of(&path);
        let (sink, recorded) = memory_sink();
        let free = tap.audio_side.as_ref().unwrap().free.clone();
        let recycle = tap.audio_side.as_ref().unwrap().recycle.clone();

        process_block(&mut tap, 1.0);
        let pool: Vec<_> = std::iter::from_fn(|| free.try_recv().ok()).collect();
        process_block(&mut tap, 2.0);
        process_block(&mut tap, 2.0);
        recycle.try_send(Vec::new()).unwrap();
        process_block(&mut tap, 3.0);
        let events = AudioEventRecorder::new(
            Box::new(sink),
            crate::audio::clock::AudioClock::started(SAMPLE_RATE),
        );
        let summary = pending.start(events).unwrap().finish().unwrap();
        drop(pool);

        let gap = AudioGap {
            sample_frame: BUFFER_FRAMES as u64,
            frames: 2 * BUFFER_FRAMES as u64,
        };
        assert_eq!(
            (
                summary.frames,
                summary.dropped_blocks,
                summary.dropped_frames
            ),
            (4 * BUFFER_FRAMES as u64, 2, 2 * BUFFER_FRAMES as u64)
        );
        assert_eq!(recorded.gaps(), [gap]);
        let samples = samples_of(&std::fs::read(&path).unwrap());
        let block_samples = BUFFER_FRAMES * 2;
        assert!(
            samples[..block_samples]
                .iter()
                .all(|s| s.to_bits() == 1.0_f32.to_bits())
        );
        assert!(is_silent(&samples[block_samples..3 * block_samples]));
        assert!(
            samples[3 * block_samples..]
                .iter()
                .all(|s| s.to_bits() == 3.0_f32.to_bits())
        );
    }

    #[test]
    fn the_message_at_the_end_names_what_is_known_and_no_cause() {
        let gaps = Gaps {
            count: 2,
            frames: 300,
            first: vec![
                AudioGap {
                    sample_frame: 100,
                    frames: 200,
                },
                AudioGap {
                    sample_frame: 900,
                    frames: 100,
                },
            ],
        };
        let summary = WavSummary {
            sample_rate: SAMPLE_RATE,
            frames: 1000,
            dropped_blocks: 3,
            dropped_frames: 300,
            gaps,
        };

        let message = gaps_message(Path::new("mix.wav"), &summary);

        assert!(message.contains("fell behind by 3 blocks"), "{message}");
        assert!(message.contains("2 gaps, 300 frames"), "{message}");
        assert!(message.contains("100 (+200), 900 (+100)"), "{message}");
        assert!(!message.contains("disk"), "{message}");
    }

    #[test]
    fn blocks_dropped_without_a_gap_are_explained_as_dropped_after_the_recording_ended() {
        let summary = WavSummary {
            sample_rate: SAMPLE_RATE,
            frames: 1000,
            dropped_blocks: 2,
            dropped_frames: 256,
            gaps: Gaps::default(),
        };

        let message = gaps_message(Path::new("mix.wav"), &summary);

        assert!(message.contains("fell behind by 2 blocks"), "{message}");
        assert!(
            message.contains("after the recording had ended"),
            "{message}"
        );
        assert!(!message.contains("0 gaps"), "{message}");
    }

    #[test]
    fn a_recording_that_was_never_set_up_cannot_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.wav");
        let (_tap, pending) = create(&path);

        let error = pending.start(AudioEventRecorder::default()).err().unwrap();

        assert!(
            matches!(&error, WavTapError::NotSetUp { path: named } if *named == path),
            "{error}"
        );
        assert!(!path.exists());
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

        assert_eq!(file.write_block(&block(0, 1.0)).unwrap(), None);
        let gap = file.write_block(&block(5, 2.0)).unwrap();
        assert_eq!(
            gap,
            Some(AudioGap {
                sample_frame: 2,
                frames: 3
            })
        );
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

        let (tap, pending) = create(&path);
        let _manager = manager_with(tap);

        let error = pending.start(AudioEventRecorder::default()).err().unwrap();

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
            .start(AudioEventRecorder::default())
            .unwrap();

        render_buffers(&mut manager, 10);

        let error = handle.finish().unwrap_err();
        assert!(matches!(error, WavTapError::TooLarge { .. }), "{error}");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(u32_at(&bytes, 52) as usize, 4 * BUFFER_FRAMES * 8);
        assert_eq!(bytes.len(), HEADER_BYTES + 4 * BUFFER_FRAMES * 8);
    }
}
