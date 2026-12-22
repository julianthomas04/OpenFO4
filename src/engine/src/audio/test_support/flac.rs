//! A tiny FLAC writer for tests: one 16-bit sine frame, mono or stereo, stored with verbatim subframes.
//! The sine rides on an offset that keeps every sample positive: a sample byte pair that looked
//! like a frame sync code would be taken for a frame boundary by the decoder's packet parser.

use std::f32::consts::TAU;

const SINE_HZ: f32 = 440.0;
const SINE_AMPLITUDE: f32 = 8000.0;
const SINE_OFFSET: f32 = 12000.0;
const VERBATIM_SUBFRAME: u8 = 0x02;
const RESERVED_SUBFRAME: u8 = 0x04;

fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |mut crc, byte| {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                crc << 1 ^ 0x07
            } else {
                crc << 1
            };
        }
        crc
    })
}

fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0u16, |mut crc, byte| {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                crc << 1 ^ 0x8005
            } else {
                crc << 1
            };
        }
        crc
    })
}

const MONO_FRAME_ASSIGNMENT: u8 = 0x08;
const STEREO_FRAME_ASSIGNMENT: u8 = 0x18;

struct Flac {
    sample_rate: u32,
    sample_count: u32,
    channels: u8,
    /// The total length the STREAMINFO block states; the frame holds `sample_count` regardless.
    stated_length: u32,
    subframe_header: u8,
    samples: Option<Vec<i16>>,
}

impl Flac {
    fn mono(sample_rate: u32, sample_count: u32) -> Self {
        Self {
            sample_rate,
            sample_count,
            channels: 1,
            stated_length: sample_count,
            subframe_header: VERBATIM_SUBFRAME,
            samples: None,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let samples: Vec<i16> = self.samples.clone().unwrap_or_else(|| {
            (0..self.sample_count)
                .map(|index| {
                    (SINE_OFFSET
                        + SINE_AMPLITUDE
                            * (TAU * SINE_HZ * index as f32 / self.sample_rate as f32).sin())
                        as i16
                })
                .collect()
        });
        let assignment = if self.channels == 2 {
            STEREO_FRAME_ASSIGNMENT
        } else {
            MONO_FRAME_ASSIGNMENT
        };

        let mut frame = vec![0xFF, 0xF8, 0x70, assignment, 0x00];
        frame.extend(((self.sample_count - 1) as u16).to_be_bytes());
        frame.push(crc8(&frame));
        for _ in 0..self.channels {
            frame.push(self.subframe_header);
            frame.extend(samples.iter().flat_map(|sample| sample.to_be_bytes()));
        }
        frame.extend(crc16(&frame).to_be_bytes());

        let frame_size = (frame.len() as u32).to_be_bytes();
        let mut file = b"fLaC".to_vec();
        file.extend([0x80, 0, 0, 34]);
        file.extend((self.sample_count as u16).to_be_bytes());
        file.extend((self.sample_count as u16).to_be_bytes());
        file.extend(&frame_size[1..]);
        file.extend(&frame_size[1..]);
        let packed = u64::from(self.sample_rate) << 44
            | u64::from(self.channels - 1) << 41
            | 15 << 36
            | u64::from(self.stated_length);
        file.extend(packed.to_be_bytes());
        file.extend([0; 16]);
        file.extend(frame);
        file
    }
}

/// A valid FLAC file of `sample_count` mono samples (at most 65536) of a sine wave.
pub fn sine_flac(sample_rate: u32, sample_count: u32) -> Vec<u8> {
    Flac::mono(sample_rate, sample_count).bytes()
}

/// `sine_flac` with two channels that carry the same sine wave.
pub fn stereo_sine_flac(sample_rate: u32, sample_count: u32) -> Vec<u8> {
    Flac {
        channels: 2,
        ..Flac::mono(sample_rate, sample_count)
    }
    .bytes()
}

/// `sine_flac` whose STREAMINFO block states no total length, as a stream encoder leaves it.
pub fn sine_flac_stating_no_length(sample_rate: u32, sample_count: u32) -> Vec<u8> {
    Flac {
        stated_length: 0,
        ..Flac::mono(sample_rate, sample_count)
    }
    .bytes()
}

/// A FLAC file whose header and frame header are valid and whose subframe type is reserved, so
/// it opens but cannot be decoded.
pub fn undecodable_flac(sample_rate: u32, sample_count: u32) -> Vec<u8> {
    Flac {
        subframe_header: RESERVED_SUBFRAME,
        ..Flac::mono(sample_rate, sample_count)
    }
    .bytes()
}

pub fn flac_of_samples(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    Flac {
        samples: Some(samples.to_vec()),
        ..Flac::mono(sample_rate, samples.len() as u32)
    }
    .bytes()
}
