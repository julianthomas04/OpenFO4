//! Clips of converted glTF files read directly, apart from the engine's importer, so that a test
//! against an installation can hold the engine to what the files say.

use std::path::Path;

use gltf::animation::util::ReadOutputs;
use serde::Deserialize;

#[derive(Deserialize, Default)]
struct Extras {
    start: Option<f32>,
    stop: Option<f32>,
    #[serde(default)]
    text_keys: Vec<TextKey>,
    #[serde(default)]
    annotations: Vec<Annotation>,
}

#[derive(Deserialize)]
struct TextKey {
    t: f32,
    key: String,
}

#[derive(Deserialize)]
struct Annotation {
    t: f32,
    text: String,
}

/// The keys of one animated property of a node; narrower values are padded with zeros.
struct Channel {
    node: String,
    times: Vec<f32>,
    values: Vec<[f32; 4]>,
    is_rotation: bool,
}

impl Channel {
    /// The time of the first key from which on the property stays at its last value.
    fn settled_at(&self, tolerance: f32) -> f32 {
        let last = *self.values.last().expect("a channel has a key");
        let is_at_last = |value: &[f32; 4]| {
            let near = |sign: f32| {
                value
                    .iter()
                    .zip(last)
                    .all(|(a, b)| (a - sign * b).abs() <= tolerance)
            };
            near(1.0) || (self.is_rotation && near(-1.0))
        };
        let settled = self
            .values
            .iter()
            .rposition(|value| !is_at_last(value))
            .map_or(0, |moving| moving + 1);
        self.times[settled]
    }
}

/// One clip of a converted file. Every lookup that finds nothing fails the test.
pub(crate) struct ConvertedClip {
    label: String,
    duration: f32,
    markers: Vec<(String, f32)>,
    channels: Vec<Channel>,
}

impl ConvertedClip {
    pub(crate) fn read(path: impl AsRef<Path>, name: &str) -> Self {
        let path = path.as_ref();
        let label = format!("{}, clip {name}", path.display());
        let bytes = std::fs::read(path).unwrap_or_else(|error| panic!("{label}: {error}"));
        let file =
            gltf::Gltf::from_slice(&bytes).unwrap_or_else(|error| panic!("{label}: {error}"));
        let animation = file
            .animations()
            .find(|animation| animation.name() == Some(name))
            .unwrap_or_else(|| panic!("{label}: the file has no such clip"));
        let extras: Extras = animation
            .extras()
            .as_ref()
            .map_or_else(Extras::default, |raw| {
                serde_json::from_str(raw.get()).unwrap_or_else(|error| panic!("{label}: {error}"))
            });
        let start = extras.start.unwrap_or(0.0);
        let channels: Vec<Channel> = animation
            .channels()
            .map(|channel| {
                let node = channel
                    .target()
                    .node()
                    .name()
                    .unwrap_or_default()
                    .to_owned();
                let reader = channel.reader(|_| file.blob.as_deref());
                let times: Vec<f32> = reader
                    .read_inputs()
                    .unwrap_or_else(|| panic!("{label}: {node} has no key times"))
                    .map(|time| time - start)
                    .collect();
                let outputs = reader
                    .read_outputs()
                    .unwrap_or_else(|| panic!("{label}: {node} has no key values"));
                let is_rotation = matches!(outputs, ReadOutputs::Rotations(_));
                let widen = |[x, y, z]: [f32; 3]| [x, y, z, 0.0];
                let values = match outputs {
                    ReadOutputs::Translations(values) | ReadOutputs::Scales(values) => {
                        values.map(widen).collect()
                    }
                    ReadOutputs::Rotations(values) => values.into_f32().collect(),
                    ReadOutputs::MorphTargetWeights(_) => {
                        panic!("{label}: {node} animates morph weights")
                    }
                };
                Channel {
                    node,
                    times,
                    values,
                    is_rotation,
                }
            })
            .collect();
        let duration = extras.stop.map_or_else(
            || {
                channels
                    .iter()
                    .filter_map(|channel| channel.times.last().copied())
                    .reduce(f32::max)
                    .unwrap_or_else(|| panic!("{label}: the clip has no key"))
            },
            |stop| stop - start,
        );
        let markers = extras
            .text_keys
            .into_iter()
            .map(|key| (key.key, key.t - start))
            .chain(
                extras
                    .annotations
                    .into_iter()
                    .map(|annotation| (annotation.text, annotation.t - start)),
            )
            .collect();
        Self {
            label,
            duration,
            markers,
            channels,
        }
    }

    pub(crate) fn duration(&self) -> f32 {
        self.duration
    }

    /// The time of the one marker called `name`, whatever its case.
    pub(crate) fn marker_time(&self, name: &str) -> f32 {
        let times: Vec<f32> = self
            .markers
            .iter()
            .filter(|(marker, _)| marker.eq_ignore_ascii_case(name))
            .map(|&(_, time)| time)
            .collect();
        let [time] = times.as_slice() else {
            panic!("{}: not exactly one marker {name}: {times:?}", self.label);
        };
        *time
    }

    /// The time from which on every property of `node` stays at its last value.
    pub(crate) fn settled_at(&self, node: &str, tolerance: f32) -> f32 {
        self.channels
            .iter()
            .filter(|channel| channel.node == node)
            .map(|channel| channel.settled_at(tolerance))
            .reduce(f32::max)
            .unwrap_or_else(|| panic!("{}: nothing animates {node}", self.label))
    }
}
