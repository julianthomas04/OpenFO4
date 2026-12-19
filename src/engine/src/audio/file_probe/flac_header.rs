//! The STREAMINFO block of a FLAC file: channel count, sample rate and length, read from the first
//! bytes without decoding anything.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

use super::sound_files::SoundFileInfo;

const MAGIC: &[u8; 4] = b"fLaC";
const STREAM_INFO_BLOCK_TYPE: u8 = 0;
const BLOCK_TYPE_MASK: u8 = 0x7F;
const STREAM_INFO_LENGTH: u32 = 34;
const BLOCK_HEADER_END: usize = MAGIC.len() + 4;
/// The sample rate, channel count, bits per sample and total samples share one big-endian u64
/// that follows the block and frame sizes (2 + 2 + 3 + 3 bytes).
const PACKED_START: usize = BLOCK_HEADER_END + 10;
const PACKED_END: usize = PACKED_START + 8;
const SAMPLE_RATE_SHIFT: u32 = 44;
const CHANNELS_SHIFT: u32 = 41;
const CHANNELS_MASK: u64 = 0x7;
const TOTAL_SAMPLES_MASK: u64 = (1 << 36) - 1;

#[derive(Debug, thiserror::Error)]
pub enum FlacHeaderError {
    #[error("the file cannot be read: {0}")]
    Read(std::io::Error),
    #[error("the file ends inside its STREAMINFO block")]
    Truncated,
    #[error("the file is not a FLAC file")]
    NotFlac,
    #[error("the first metadata block of the file is not STREAMINFO")]
    FirstBlockNotStreamInfo,
    #[error("the STREAMINFO block is {0} bytes long, not {STREAM_INFO_LENGTH}")]
    StreamInfoLength(u32),
    #[error("the STREAMINFO block states no sample rate")]
    NoSampleRate,
    #[error("the STREAMINFO block states no length")]
    NoLength,
}

/// The audio parameters of the FLAC file at `path`.
pub fn read_stream_info(path: &Path) -> Result<SoundFileInfo, FlacHeaderError> {
    let mut header = [0u8; PACKED_END];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| match error.kind() {
            ErrorKind::UnexpectedEof => FlacHeaderError::Truncated,
            _ => FlacHeaderError::Read(error),
        })?;
    parse_stream_info(&header)
}

/// `header` holds the first `PACKED_END` bytes of the file.
pub fn parse_stream_info(header: &[u8; PACKED_END]) -> Result<SoundFileInfo, FlacHeaderError> {
    if &header[..MAGIC.len()] != MAGIC {
        return Err(FlacHeaderError::NotFlac);
    }
    if header[MAGIC.len()] & BLOCK_TYPE_MASK != STREAM_INFO_BLOCK_TYPE {
        return Err(FlacHeaderError::FirstBlockNotStreamInfo);
    }
    let length = u32::from_be_bytes([0, header[5], header[6], header[7]]);
    if length != STREAM_INFO_LENGTH {
        return Err(FlacHeaderError::StreamInfoLength(length));
    }
    let mut packed = [0u8; 8];
    packed.copy_from_slice(&header[PACKED_START..PACKED_END]);
    let packed = u64::from_be_bytes(packed);
    let sample_rate = (packed >> SAMPLE_RATE_SHIFT) as u32;
    let frames = packed & TOTAL_SAMPLES_MASK;
    if sample_rate == 0 {
        return Err(FlacHeaderError::NoSampleRate);
    }
    if frames == 0 {
        return Err(FlacHeaderError::NoLength);
    }
    Ok(SoundFileInfo {
        channels: ((packed >> CHANNELS_SHIFT) & CHANNELS_MASK) as u8 + 1,
        sample_rate,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(sample_rate: u64, channels: u64, frames: u64) -> [u8; PACKED_END] {
        let mut bytes = [0u8; PACKED_END];
        bytes[..4].copy_from_slice(MAGIC);
        bytes[5..8].copy_from_slice(&STREAM_INFO_LENGTH.to_be_bytes()[1..]);
        let packed =
            sample_rate << SAMPLE_RATE_SHIFT | (channels - 1) << CHANNELS_SHIFT | 15 << 36 | frames;
        bytes[PACKED_START..].copy_from_slice(&packed.to_be_bytes());
        bytes
    }

    #[test]
    fn the_channels_sample_rate_and_length_are_read_from_the_stream_info() {
        let info = parse_stream_info(&header(48_000, 2, 123_456)).unwrap();

        assert_eq!(
            info,
            SoundFileInfo {
                channels: 2,
                sample_rate: 48_000,
                frames: 123_456
            }
        );
    }

    #[test]
    fn a_length_beyond_thirty_two_bits_is_kept() {
        let frames = (1 << 36) - 1;

        let info = parse_stream_info(&header(44_100, 1, frames)).unwrap();

        assert_eq!((info.channels, info.frames), (1, frames));
    }

    #[test]
    fn the_last_metadata_flag_of_the_first_block_does_not_matter() {
        let mut bytes = header(48_000, 1, 10);
        bytes[4] |= 0x80;

        assert_eq!(parse_stream_info(&bytes).unwrap().channels, 1);
    }

    #[test]
    fn a_file_without_the_flac_magic_is_rejected() {
        let mut bytes = header(48_000, 1, 10);
        bytes[..4].copy_from_slice(b"RIFF");

        assert!(matches!(
            parse_stream_info(&bytes),
            Err(FlacHeaderError::NotFlac)
        ));
    }

    #[test]
    fn a_first_block_that_is_not_stream_info_is_rejected() {
        let mut bytes = header(48_000, 1, 10);
        bytes[4] = 4;

        assert!(matches!(
            parse_stream_info(&bytes),
            Err(FlacHeaderError::FirstBlockNotStreamInfo)
        ));
    }

    #[test]
    fn a_stream_info_of_the_wrong_length_is_rejected() {
        let mut bytes = header(48_000, 1, 10);
        bytes[7] = 20;

        assert!(matches!(
            parse_stream_info(&bytes),
            Err(FlacHeaderError::StreamInfoLength(20))
        ));
    }

    #[test]
    fn a_stream_info_without_sample_rate_or_length_is_rejected() {
        assert!(matches!(
            parse_stream_info(&header(0, 1, 10)),
            Err(FlacHeaderError::NoSampleRate)
        ));
        assert!(matches!(
            parse_stream_info(&header(48_000, 1, 0)),
            Err(FlacHeaderError::NoLength)
        ));
    }

    #[test]
    fn a_file_shorter_than_the_stream_info_is_truncated() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("short.flac");
        std::fs::write(&path, &header(48_000, 1, 10)[..20]).unwrap();

        assert!(matches!(
            read_stream_info(&path),
            Err(FlacHeaderError::Truncated)
        ));
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_a_read_error() {
        let root = tempfile::tempdir().unwrap();

        assert!(matches!(
            read_stream_info(&root.path().join("absent.flac")),
            Err(FlacHeaderError::Read(_))
        ));
    }
}
