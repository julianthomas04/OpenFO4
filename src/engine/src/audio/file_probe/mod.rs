//! Startup check of the converted sound files a feature can play: absent files are skipped and
//! logged once, every other problem is an error.

mod flac_header;
mod sound_files;

use std::collections::{BTreeSet, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use kira::sound::FromFileError;

pub use flac_header::FlacHeaderError;
pub use sound_files::{SoundFileInfo, SoundFileState, SoundFiles};

use super::music_output::open_stream;
use super::sound_resolve::ReachableSound;

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("the audio folder {0} is missing; run the installer")]
    DirectoryMissing(PathBuf),
    #[error("cannot check {path}: {source}")]
    Check {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(
        "{label} {path} cannot be opened; the installer converts it from the game, \
         so run the installer again: {source}"
    )]
    Open {
        label: String,
        path: PathBuf,
        source: FromFileError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SoundProbeError {
    #[error(transparent)]
    Probe(#[from] ProbeError),
    #[error(
        "{label} {path} has no usable FLAC header; the installer converts it from the game, \
         so run the installer again: {source}"
    )]
    Header {
        label: String,
        path: PathBuf,
        source: FlacHeaderError,
    },
}

/// Checks the audio folder and every file key under it, and returns the keys of the files that
/// are absent; each absent file is logged once as `<label> <path> is missing and will not play`.
/// A missing audio folder, a file that cannot be checked, and a present file that `open` rejects
/// are errors.
pub(super) fn probe_files<'a>(
    label: &str,
    file_keys: impl IntoIterator<Item = &'a str>,
    audio_dir: &Path,
    open: impl Fn(&Path) -> Result<(), FromFileError>,
) -> Result<HashSet<String>, ProbeError> {
    require_directory(audio_dir)?;
    let mut missing = HashSet::new();
    for file_key in file_keys.into_iter().collect::<BTreeSet<_>>() {
        let path = audio_dir.join(file_key);
        let present = path.try_exists().map_err(|source| ProbeError::Check {
            path: path.clone(),
            source,
        })?;
        if !present {
            tracing::error!("{label} {} is missing and will not play", path.display());
            missing.insert(file_key.to_string());
            continue;
        }
        open(&path).map_err(|source| ProbeError::Open {
            label: label.to_string(),
            path,
            source,
        })?;
    }
    Ok(missing)
}

/// `probe_files` for the files of `sounds`, each opened as playback opens it, and the header of
/// every present file read. A sound left with no file is logged once as
/// `<label> <descriptor> has no file left; it is silent`. A present file without a usable FLAC
/// header is an error.
pub(super) fn probe_sounds(
    label: &str,
    sounds: &[ReachableSound],
    audio_dir: &Path,
) -> Result<SoundFiles, SoundProbeError> {
    let file_keys: BTreeSet<&str> = sounds
        .iter()
        .flat_map(|sound| sound.file_keys.iter().map(String::as_str))
        .collect();
    let missing = probe_files(label, file_keys.iter().copied(), audio_dir, |path| {
        open_stream(path, false).map(|_| ())
    })?;
    let mut states = Vec::with_capacity(file_keys.len());
    for file_key in &file_keys {
        let state = if missing.contains(*file_key) {
            SoundFileState::Missing
        } else {
            let path = audio_dir.join(file_key);
            let info =
                flac_header::read_stream_info(&path).map_err(|source| SoundProbeError::Header {
                    label: label.to_string(),
                    path,
                    source,
                })?;
            SoundFileState::Present(info)
        };
        states.push(((*file_key).to_string(), state));
    }
    for sound in sounds
        .iter()
        .filter(|sound| sound.file_keys.iter().all(|key| missing.contains(key)))
    {
        tracing::warn!(
            "{label} {} has no file left; it is silent",
            sound.descriptor
        );
    }
    Ok(SoundFiles::new(states))
}

pub(super) fn probe_sound_file(
    label: &str,
    path: &Path,
) -> Result<SoundFileState, SoundProbeError> {
    if !path.try_exists().map_err(|source| ProbeError::Check {
        path: path.to_owned(),
        source,
    })? {
        return Ok(SoundFileState::Missing);
    }
    open_stream(path, false).map_err(|source| ProbeError::Open {
        label: label.to_owned(),
        path: path.to_owned(),
        source,
    })?;
    let info = flac_header::read_stream_info(path).map_err(|source| SoundProbeError::Header {
        label: label.to_owned(),
        path: path.to_owned(),
        source,
    })?;
    Ok(SoundFileState::Present(info))
}

pub(super) fn require_directory(audio_dir: &Path) -> Result<(), ProbeError> {
    match std::fs::metadata(audio_dir) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(ProbeError::DirectoryMissing(audio_dir.to_path_buf())),
        Err(source) if source.kind() == ErrorKind::NotFound => {
            Err(ProbeError::DirectoryMissing(audio_dir.to_path_buf()))
        }
        Err(source) => Err(ProbeError::Check {
            path: audio_dir.to_path_buf(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::test_support::{
        HALF_SECOND_SAMPLES, SAMPLE_RATE, SharedBuffer, sine_flac, sine_flac_stating_no_length,
        stereo_sine_flac, undecodable_flac, write_audio_file,
    };

    const PRESENT: &str = "sound/present.flac";
    const ABSENT: &str = "sound/absent.flac";
    const OTHER_ABSENT: &str = "sound/other_absent.flac";

    fn sound(descriptor: &str, file_keys: &[&str]) -> ReachableSound {
        ReachableSound {
            descriptor: descriptor.to_string(),
            file_keys: file_keys.iter().map(ToString::to_string).collect(),
        }
    }

    fn install() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        write_audio_file(
            root.path(),
            PRESENT,
            &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );
        root
    }

    fn audio_dir(root: &tempfile::TempDir) -> PathBuf {
        root.path().join("audio")
    }

    #[test]
    fn the_absent_files_are_returned_and_each_is_logged_once() {
        let root = install();
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=warn");
        let sounds = [sound("a", &[PRESENT, ABSENT]), sound("b", &[ABSENT])];

        let files = probe_sounds("test sound", &sounds, &audio_dir(&root)).unwrap();

        assert_eq!(files.missing(), BTreeSet::from([ABSENT]));
        let logged = log.drain();
        let missing_lines = logged.lines().filter(|line| line.contains("is missing"));
        assert_eq!(missing_lines.count(), 1, "{logged}");
        assert!(logged.contains("test sound"), "{logged}");
    }

    #[test]
    fn a_sound_left_with_no_file_is_logged_and_one_with_a_file_left_is_not() {
        let root = install();
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=warn");
        let sounds = [
            sound("kept", &[PRESENT, ABSENT]),
            sound("lost", &[ABSENT, OTHER_ABSENT]),
        ];

        probe_sounds("test sound", &sounds, &audio_dir(&root)).unwrap();

        let logged = log.drain();
        let silent_lines: Vec<&str> = logged
            .lines()
            .filter(|line| line.contains("has no file left"))
            .collect();
        assert_eq!(silent_lines.len(), 1, "{logged}");
        assert!(
            silent_lines[0].contains("test sound lost has no file left"),
            "{logged}"
        );
    }

    #[test]
    fn a_missing_audio_folder_is_an_error() {
        let root = tempfile::tempdir().unwrap();

        let error = probe_sounds("test sound", &[], &audio_dir(&root)).unwrap_err();

        assert!(
            matches!(&error, SoundProbeError::Probe(ProbeError::DirectoryMissing(path)) if *path == audio_dir(&root)),
            "{error:?}"
        );
    }

    #[test]
    fn a_file_with_a_readable_header_passes_even_when_its_body_cannot_be_decoded() {
        let root = install();
        write_audio_file(
            root.path(),
            PRESENT,
            &undecodable_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );

        let files =
            probe_sounds("test sound", &[sound("a", &[PRESENT])], &audio_dir(&root)).unwrap();

        assert_eq!(files.missing(), BTreeSet::new());
    }

    #[test]
    fn a_present_file_is_probed_for_its_channels_sample_rate_and_length() {
        let root = install();

        let files =
            probe_sounds("test sound", &[sound("a", &[PRESENT])], &audio_dir(&root)).unwrap();

        assert_eq!(
            files.info(PRESENT),
            Some(&SoundFileInfo {
                channels: 1,
                sample_rate: SAMPLE_RATE,
                frames: u64::from(HALF_SECOND_SAMPLES),
            })
        );
        assert_eq!(files.info(ABSENT), None);
    }

    #[test]
    fn a_stereo_file_is_probed_with_two_channels() {
        let root = install();
        write_audio_file(
            root.path(),
            PRESENT,
            &stereo_sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );

        let files =
            probe_sounds("test sound", &[sound("a", &[PRESENT])], &audio_dir(&root)).unwrap();

        assert_eq!(files.info(PRESENT).map(|info| info.channels), Some(2));
    }

    #[test]
    fn a_file_behind_an_id3_tag_is_opened_and_probed_like_the_decoder_reads_it() {
        let root = install();
        let tag = [b"ID3\x04\x00\x00\x00\x00\x00\x04".as_slice(), &[0u8; 4]].concat();
        let flac = stereo_sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES);
        write_audio_file(root.path(), PRESENT, &[tag, flac].concat());

        let files =
            probe_sounds("test sound", &[sound("a", &[PRESENT])], &audio_dir(&root)).unwrap();

        assert_eq!(files.info(PRESENT).map(|info| info.channels), Some(2));
    }
    #[test]
    fn a_file_that_states_no_length_is_rejected_naming_the_file() {
        let root = install();
        write_audio_file(
            root.path(),
            PRESENT,
            &sine_flac_stating_no_length(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );

        let error =
            probe_sounds("test sound", &[sound("a", &[PRESENT])], &audio_dir(&root)).unwrap_err();

        assert!(error.to_string().contains("present.flac"), "{error}");
    }

    #[test]
    fn a_header_that_states_no_length_names_the_file_in_its_message() {
        let error = SoundProbeError::Header {
            label: "test sound".to_string(),
            path: PathBuf::from("sound/present.flac"),
            source: FlacHeaderError::NoLength,
        };

        let message = error.to_string();

        assert!(
            message.contains("present.flac") && message.contains("states no length"),
            "{message}"
        );
    }
    #[test]
    fn a_header_that_states_no_sample_rate_names_the_file_in_its_message() {
        let error = SoundProbeError::Header {
            label: "test sound".to_string(),
            path: PathBuf::from("sound/present.flac"),
            source: FlacHeaderError::NoSampleRate,
        };

        let message = error.to_string();

        assert!(
            message.contains("present.flac") && message.contains("states no sample rate"),
            "{message}"
        );
    }
    #[test]
    fn a_file_that_cannot_be_opened_is_an_error_naming_the_kind_of_sound_and_the_file() {
        let root = install();
        write_audio_file(root.path(), PRESENT, b"not audio");

        let error =
            probe_sounds("test sound", &[sound("a", &[PRESENT])], &audio_dir(&root)).unwrap_err();

        assert!(
            matches!(&error, SoundProbeError::Probe(ProbeError::Open { label, path, .. })
                if label == "test sound" && path.ends_with("present.flac")),
            "{error:?}"
        );
        assert!(error.to_string().starts_with("test sound "), "{error}");
    }
}
