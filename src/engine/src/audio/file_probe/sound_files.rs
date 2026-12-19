//! What the startup probe learned about the sound files a feature can play: which are absent, and
//! the audio parameters of the others.

use std::collections::{BTreeSet, HashMap};

/// What the header of a converted sound file states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundFileInfo {
    pub channels: u8,
    pub sample_rate: u32,
    /// Samples per channel.
    pub frames: u64,
}

/// What the probe found for one file key; a key the probe never saw has no state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundFileState {
    Missing,
    Present(SoundFileInfo),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SoundFiles {
    states: HashMap<String, SoundFileState>,
}

impl SoundFiles {
    pub fn new(states: impl IntoIterator<Item = (String, SoundFileState)>) -> Self {
        Self {
            states: states.into_iter().collect(),
        }
    }

    /// The file keys known to be absent from the install.
    pub fn missing(&self) -> BTreeSet<&str> {
        self.states
            .iter()
            .filter(|(_, state)| **state == SoundFileState::Missing)
            .map(|(key, _)| key.as_str())
            .collect()
    }

    pub fn is_missing(&self, file_key: &str) -> bool {
        self.states.get(file_key) == Some(&SoundFileState::Missing)
    }

    /// The header of a file the probe found; `None` for an absent or unprobed file.
    pub fn info(&self, file_key: &str) -> Option<&SoundFileInfo> {
        match self.states.get(file_key) {
            Some(SoundFileState::Present(info)) => Some(info),
            Some(SoundFileState::Missing) | None => None,
        }
    }

    /// Joins the findings of another probe; for a key both saw, the later finding stands.
    pub fn extend(&mut self, other: SoundFiles) {
        self.states.extend(other.states);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(channels: u8) -> SoundFileInfo {
        SoundFileInfo {
            channels,
            sample_rate: 48_000,
            frames: 480,
        }
    }

    fn entry(key: &str, state: SoundFileState) -> (String, SoundFileState) {
        (key.to_string(), state)
    }

    #[test]
    fn extending_joins_the_missing_and_the_present_files() {
        let mut files = SoundFiles::new([
            entry("a", SoundFileState::Missing),
            entry("b", SoundFileState::Present(info(1))),
        ]);
        files.extend(SoundFiles::new([
            entry("c", SoundFileState::Missing),
            entry("d", SoundFileState::Present(info(2))),
        ]));

        assert_eq!(files.missing(), BTreeSet::from(["a", "c"]));
        assert_eq!(files.info("b"), Some(&info(1)));
        assert_eq!(files.info("d"), Some(&info(2)));
    }

    #[test]
    fn a_key_is_missing_present_or_unprobed_and_never_two_of_them() {
        let files = SoundFiles::new([
            entry("gone", SoundFileState::Missing),
            entry("here", SoundFileState::Present(info(1))),
        ]);

        assert!(files.is_missing("gone") && files.info("gone").is_none());
        assert!(!files.is_missing("here") && files.info("here").is_some());
        assert!(!files.is_missing("unseen") && files.info("unseen").is_none());
    }

    #[test]
    fn a_later_finding_for_a_key_replaces_the_earlier_one() {
        let mut files = SoundFiles::new([entry("a", SoundFileState::Missing)]);

        files.extend(SoundFiles::new([entry(
            "a",
            SoundFileState::Present(info(1)),
        )]));

        assert!(!files.is_missing("a"));
        assert_eq!(files.info("a"), Some(&info(1)));
    }
}
