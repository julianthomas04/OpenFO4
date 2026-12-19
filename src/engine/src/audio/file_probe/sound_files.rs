//! What the startup probe learned about the sound files a feature can play: which are absent, and
//! the audio parameters of the others.

use std::collections::{HashMap, HashSet};

/// What the header of a converted sound file states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundFileInfo {
    pub channels: u8,
    pub sample_rate: u32,
    /// Samples per channel.
    pub frames: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SoundFiles {
    missing: HashSet<String>,
    present: HashMap<String, SoundFileInfo>,
}

impl SoundFiles {
    pub fn new(missing: HashSet<String>, present: HashMap<String, SoundFileInfo>) -> Self {
        Self { missing, present }
    }

    /// The file keys known to be absent from the install.
    pub fn missing(&self) -> &HashSet<String> {
        &self.missing
    }

    pub fn is_missing(&self, file_key: &str) -> bool {
        self.missing.contains(file_key)
    }

    /// The header of a file the probe found; `None` for an absent or unprobed file.
    pub fn info(&self, file_key: &str) -> Option<&SoundFileInfo> {
        self.present.get(file_key)
    }

    pub fn extend(&mut self, other: SoundFiles) {
        self.missing.extend(other.missing);
        self.present.extend(other.present);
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

    #[test]
    fn extending_joins_the_missing_and_the_present_files() {
        let mut files = SoundFiles::new(
            HashSet::from(["a".to_string()]),
            HashMap::from([("b".to_string(), info(1))]),
        );
        files.extend(SoundFiles::new(
            HashSet::from(["c".to_string()]),
            HashMap::from([("d".to_string(), info(2))]),
        ));

        assert!(files.is_missing("a") && files.is_missing("c"));
        assert_eq!(files.info("b"), Some(&info(1)));
        assert_eq!(files.info("d"), Some(&info(2)));
        assert_eq!(files.info("a"), None);
    }
}
