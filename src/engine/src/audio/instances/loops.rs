//! Where a looping sound instance repeats: the loop points the installer read from its file, or
//! the whole file when it has none.

use kira::sound::{PlaybackPosition, Region};

use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::audio::file_probe::SoundFileInfo;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoopError {
    #[error(
        "the loop points of {file_key} are for {row_rate} Hz but the file is {file_rate} Hz; \
         run the installer again"
    )]
    RateMismatch {
        file_key: String,
        row_rate: u32,
        file_rate: u32,
    },
    #[error(
        "the loop of {file_key} ends at frame {loop_end} but the file has {frames} frames; \
         run the installer again"
    )]
    EndsBeyondFile {
        file_key: String,
        loop_end: u64,
        frames: u64,
    },
    #[error(
        "the loop of {file_key} repeats {play_count} times; only loops that repeat endlessly play"
    )]
    FiniteCount { file_key: String, play_count: u32 },
    #[error("the file {file_key} was not probed, so its loop cannot be placed")]
    Unprobed { file_key: String },
}

/// The region a loop of `file_key` repeats. The sound plays from its start and, on reaching the end
/// of the region, jumps back to the start of it. A file with a row repeats the frames
/// `loop_start..=loop_end`, as the `smpl` chunk spells them (kira ends a region before its end
/// position, so one frame is added). ASSUMED: a file without a row, whose descriptor loops,
/// repeats as a whole; that is how the game plays the compressed (XWM) files, whose chunks carry
/// no loop.
pub fn loop_region(
    file_key: &str,
    info: Option<&SoundFileInfo>,
    loops: &SoundFileLoops,
) -> Result<Region, LoopError> {
    let info = info.ok_or_else(|| LoopError::Unprobed {
        file_key: file_key.to_owned(),
    })?;
    let Some(row) = loops.get(file_key) else {
        return Ok(Region::from(..));
    };
    if row.sample_rate != info.sample_rate {
        return Err(LoopError::RateMismatch {
            file_key: file_key.to_owned(),
            row_rate: row.sample_rate,
            file_rate: info.sample_rate,
        });
    }
    if row.loop_end >= info.frames {
        return Err(LoopError::EndsBeyondFile {
            file_key: file_key.to_owned(),
            loop_end: row.loop_end,
            frames: info.frames,
        });
    }
    if row.play_count != 0 {
        return Err(LoopError::FiniteCount {
            file_key: file_key.to_owned(),
            play_count: row.play_count,
        });
    }
    Ok(Region::from(
        sample_position(row.loop_start)..sample_position(row.loop_end + 1),
    ))
}

fn sample_position(frame: u64) -> PlaybackPosition {
    PlaybackPosition::Samples(
        usize::try_from(frame).expect("a frame count that fits the file fits usize"),
    )
}

#[cfg(test)]
mod tests {
    use kira::sound::EndPosition;

    use super::*;
    use crate::assets::db::sound_file_loops::SoundFileLoop;

    const FILE: &str = "sound/fx/loop.flac";

    fn info(sample_rate: u32, frames: u64) -> SoundFileInfo {
        SoundFileInfo {
            channels: 1,
            sample_rate,
            frames,
        }
    }

    fn loops_of(start: u64, end: u64, sample_rate: u32) -> SoundFileLoops {
        SoundFileLoops::new([(
            FILE.to_owned(),
            SoundFileLoop {
                loop_start: start,
                loop_end: end,
                play_count: 0,
                sample_rate,
            },
        )])
    }

    #[test]
    fn a_row_repeats_its_frames_including_the_last_one() {
        let region = loop_region(
            FILE,
            Some(&info(8_000, 4_000)),
            &loops_of(1_000, 3_000, 8_000),
        )
        .unwrap();

        assert_eq!(region.start, PlaybackPosition::Samples(1_000));
        assert_eq!(
            region.end,
            EndPosition::Custom(PlaybackPosition::Samples(3_001))
        );
    }

    #[test]
    fn the_last_frame_of_the_file_can_end_the_loop() {
        let region =
            loop_region(FILE, Some(&info(8_000, 4_000)), &loops_of(0, 3_999, 8_000)).unwrap();

        assert_eq!(
            region.end,
            EndPosition::Custom(PlaybackPosition::Samples(4_000))
        );
    }

    #[test]
    fn assumed_a_file_without_a_row_repeats_as_a_whole() {
        let region =
            loop_region(FILE, Some(&info(8_000, 4_000)), &SoundFileLoops::default()).unwrap();

        assert_eq!(region.start, PlaybackPosition::Samples(0));
        assert_eq!(region.end, EndPosition::EndOfAudio);
    }

    #[test]
    fn a_row_for_another_sample_rate_than_the_file_is_an_error_naming_the_file() {
        let error =
            loop_region(FILE, Some(&info(8_000, 4_000)), &loops_of(1, 2, 44_100)).unwrap_err();

        assert!(
            matches!(&error, LoopError::RateMismatch { file_key, .. } if file_key == FILE),
            "{error}"
        );
        assert!(error.to_string().contains(FILE), "{error}");
    }

    #[test]
    fn a_loop_that_ends_beyond_the_file_is_an_error() {
        let error =
            loop_region(FILE, Some(&info(8_000, 4_000)), &loops_of(1, 4_000, 8_000)).unwrap_err();

        assert!(matches!(error, LoopError::EndsBeyondFile { .. }), "{error}");
    }

    #[test]
    fn a_loop_that_repeats_a_finite_number_of_times_is_an_error_naming_the_file() {
        let mut loops_table = loops_of(1_000, 3_000, 8_000);
        let row = *loops_table.get(FILE).unwrap();
        loops_table = SoundFileLoops::new([(
            FILE.to_owned(),
            SoundFileLoop {
                play_count: 2,
                ..row
            },
        )]);

        let error = loop_region(FILE, Some(&info(8_000, 4_000)), &loops_table).unwrap_err();

        assert!(
            matches!(&error, LoopError::FiniteCount { file_key, play_count: 2 } if file_key == FILE),
            "{error}"
        );
    }

    #[test]
    fn a_file_that_was_not_probed_is_an_error() {
        let error = loop_region(FILE, None, &SoundFileLoops::default()).unwrap_err();

        assert!(matches!(error, LoopError::Unprobed { .. }), "{error}");
    }
}
