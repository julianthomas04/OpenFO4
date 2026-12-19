//! Pitch and volume of one sound, from its descriptor, output model and category chain.
//!
//! Static attenuation values are positive attenuation, so they subtract from the level. The
//! formula is INFERRED from the descriptor fields, not documented by the game:
//!
//! - playback rate = 1 + (frequency shift + U(-frequency variance, +frequency variance)) / 100,
//!   both in percent;
//! - gain in dB = the sum of: minus the static attenuation in dB, U(-dB variance, +dB variance),
//!   minus the output model static attenuation, 20 log10 of the channel gain, and 20 log10 of
//!   the multiplier of every category of the chain up to the root.
//!
//! A sound that plays steadily, as a loop does, takes the same formulas with both variances left
//! out.

use std::collections::{HashMap, HashSet};

use super::decibels::amplitude_to_db;
use crate::assets::db::music::SoundCategory;
use crate::assets::db::sound_catalog::{SoundDescriptor, SoundOutputModel};
use crate::random::RandomSource;

/// The looping type lives in the second byte of the descriptor's flags: loop `0x08`, envelope
/// fast `0x10`, envelope slow `0x20` (the Skyrim descriptor layout, assumed to carry over). The
/// other bits of that byte, set on every footstep layer, do not loop.
const LOOPING_TYPE_MASK: u32 = 0x3800;
/// `SoundOutputModel.Type` as Mutagen names it: `UsesHrtf` is a positional source without a speaker
/// matrix (no channel rows), `DefinedSpeakerOutput` carries one.
const OUTPUT_TYPE_USES_HRTF: u32 = 0;
/// What a positional source located at the listener gives each front speaker: no direction and no
/// distance, so the whole signal. A 3D playback path replaces `listener_position_gain` in one place.
const FULL_SHARE_AT_LISTENER: f32 = 1.0;
/// The model's rows are per input channel of the file: row 0 takes a mono file, rows 1 and 2 the
/// left and right channel of a stereo file (the converted SOPM data of the game, all 91 speaker
/// models, and the level measured for a stereo UI sound agree).
const MONO_INPUT_CHANNEL: u32 = 0;
const STEREO_LEFT_INPUT_CHANNEL: u32 = 1;
const STEREO_RIGHT_INPUT_CHANNEL: u32 = 2;
const LEFT_SPEAKER: &str = "L";
const RIGHT_SPEAKER: &str = "R";
const CENTER_SPEAKER: &str = "C";
/// Assumption: the game data holds only the per-speaker table and no fold-down setting, so a model
/// that sends a mono source to the center speaker alone is folded into the front pair with the
/// equal-power gain, -3 dB per side.
const CENTER_FOLD_DOWN_GAIN: f32 = std::f32::consts::FRAC_1_SQRT_2;
const CENTIDB_PER_DB: f32 = 100.0;
const PERCENT: f32 = 100.0;

/// Where a sound's source sits against the listener, stated by whoever plays it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourcePlacement {
    /// The model's speaker matrix decides; a positional (HRTF) model has none, so it is an error.
    Speakers,
    /// The source is located at the listener: no direction and no distance, so a positional
    /// (HRTF) model gives the whole signal to both front speakers.
    AtListener,
    /// The source stands in the world. The mix is the one of a source at the listener: the model's
    /// rows give the channel shares, a positional (HRTF) model the whole signal, and there is no
    /// panning by direction (none was measured in the original). The loss with distance is not part
    /// of the mix, see `distance_gain`.
    Positioned,
}

/// The channel layout of the sound file a mix is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChannels {
    Mono,
    Stereo,
}

impl FileChannels {
    /// A file of any other channel count has no row of the output model to go through.
    pub fn of(count: u8) -> Result<Self, MixError> {
        match count {
            1 => Ok(Self::Mono),
            2 => Ok(Self::Stereo),
            count => Err(MixError::UnsupportedChannelCount(count)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerMix {
    pub playback_rate: f64,
    pub gain_db: f32,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum MixError {
    #[error("sound descriptor {0} names no sound category")]
    NoCategory(String),
    #[error("sound category {0} is not in the catalog")]
    UnknownCategory(String),
    #[error("sound category {0} has no static multiplier")]
    CategoryWithoutMultiplier(String),
    #[error("sound category {category} has the unusable multiplier {multiplier}")]
    InvalidMultiplier { category: String, multiplier: f32 },
    #[error("sound category {0} has a parent cycle")]
    CategoryCycle(String),
    #[error("sound output model {model} has no {speaker} share for input channel {input_channel}")]
    MissingChannel {
        model: String,
        input_channel: u32,
        speaker: &'static str,
    },
    #[error(
        "a sound file with {0} channels cannot go through an output model; only mono and stereo can"
    )]
    UnsupportedChannelCount(u8),
    #[error(
        "sound output model {model} sends {left} percent to L and {right} percent to R; \
         the gain for unequal shares is undecided"
    )]
    UnequalChannelShares {
        model: String,
        left: i32,
        right: i32,
    },
    #[error("sound output model {model} has the negative share {percent} percent")]
    NegativeChannelShare { model: String, percent: i32 },
    #[error("sound descriptor {descriptor} yields the unusable playback rate {rate}")]
    InvalidPlaybackRate { descriptor: String, rate: f64 },
}

/// Whether the descriptor's looping type is set.
pub fn is_looping(descriptor: &SoundDescriptor) -> bool {
    descriptor.looping_flags & LOOPING_TYPE_MASK != 0
}

impl LayerMix {
    /// Draws the pitch and volume variance for one layer: the frequency variance first, then the
    /// dB variance.
    pub fn draw(
        descriptor: &SoundDescriptor,
        model: &SoundOutputModel,
        categories: &HashMap<String, SoundCategory>,
        channels: FileChannels,
        rng: &mut dyn RandomSource,
    ) -> Result<Self, MixError> {
        Self::draw_placed(
            descriptor,
            model,
            categories,
            channels,
            SourcePlacement::Speakers,
            rng,
        )
    }

    /// `draw` for a source with the stated placement.
    pub fn draw_placed(
        descriptor: &SoundDescriptor,
        model: &SoundOutputModel,
        categories: &HashMap<String, SoundCategory>,
        channels: FileChannels,
        placement: SourcePlacement,
        rng: &mut dyn RandomSource,
    ) -> Result<Self, MixError> {
        let frequency_variance = rng.symmetric(descriptor.freq_variance_pct.unsigned_abs() as f32);
        let playback_rate = playback_rate(descriptor, frequency_variance)?;
        let volume_variance = rng.symmetric(descriptor.db_variance.unsigned_abs() as f32);
        let gain_db = gain_db(
            descriptor,
            model,
            categories,
            channels,
            placement,
            volume_variance,
        )?;
        Ok(Self {
            playback_rate,
            gain_db,
        })
    }

    /// The pitch and volume of a sound that plays without variance, as a loop does: the
    /// frequency shift and the static gains, and no draw.
    pub fn steady(
        descriptor: &SoundDescriptor,
        model: &SoundOutputModel,
        categories: &HashMap<String, SoundCategory>,
        channels: FileChannels,
    ) -> Result<Self, MixError> {
        Self::steady_placed(
            descriptor,
            model,
            categories,
            channels,
            SourcePlacement::Speakers,
        )
    }

    /// `steady` for a source with the stated placement.
    pub fn steady_placed(
        descriptor: &SoundDescriptor,
        model: &SoundOutputModel,
        categories: &HashMap<String, SoundCategory>,
        channels: FileChannels,
        placement: SourcePlacement,
    ) -> Result<Self, MixError> {
        Ok(Self {
            playback_rate: playback_rate(descriptor, 0.0)?,
            gain_db: gain_db(descriptor, model, categories, channels, placement, 0.0)?,
        })
    }
}
fn playback_rate(descriptor: &SoundDescriptor, variance: f32) -> Result<f64, MixError> {
    let rate = 1.0 + (f64::from(descriptor.freq_shift_pct) + f64::from(variance)) / 100.0;
    if rate > 0.0 {
        Ok(rate)
    } else {
        Err(MixError::InvalidPlaybackRate {
            descriptor: descriptor.form_key.clone(),
            rate,
        })
    }
}

fn gain_db(
    descriptor: &SoundDescriptor,
    model: &SoundOutputModel,
    categories: &HashMap<String, SoundCategory>,
    channels: FileChannels,
    placement: SourcePlacement,
    variance: f32,
) -> Result<f32, MixError> {
    Ok(
        -(descriptor.static_attenuation_centidb as f32 / CENTIDB_PER_DB) + variance
            - model.static_attenuation_db
            + amplitude_to_db(channel_gain(model, channels, placement)?)
            + category_chain_db(descriptor, categories)?,
    )
}

/// The gain of the file's channels through the model. A mono file takes input channel 0: the
/// share of the left and right speaker, or, for a model with neither, the center speaker's share
/// folded down (see `CENTER_FOLD_DOWN_GAIN`), so the UI models are not silent. A stereo file takes
/// input channels 1 and 2: its left channel's share of the left speaker and its right channel's
/// share of the right speaker. A positional (HRTF) model has no matrix: it mixes only for a source
/// stated to be at the listener, else it is an error, as are unequal speaker shares (not decided)
/// and a speaker-defined model without its shares.
fn channel_gain(
    model: &SoundOutputModel,
    channels: FileChannels,
    placement: SourcePlacement,
) -> Result<f32, MixError> {
    if placement != SourcePlacement::Speakers && model.output_type == OUTPUT_TYPE_USES_HRTF {
        return Ok(listener_position_gain());
    }
    let share = |input_channel: u32, speaker: &'static str| {
        model
            .channels
            .iter()
            .find(|channel| channel.input_channel == input_channel && channel.speaker == speaker)
            .map(|channel| channel.percent)
            .ok_or_else(|| MixError::MissingChannel {
                model: model.form_key.clone(),
                input_channel,
                speaker,
            })
    };
    let (left, right) = match channels {
        FileChannels::Mono => (
            share(MONO_INPUT_CHANNEL, LEFT_SPEAKER)?,
            share(MONO_INPUT_CHANNEL, RIGHT_SPEAKER)?,
        ),
        FileChannels::Stereo => (
            share(STEREO_LEFT_INPUT_CHANNEL, LEFT_SPEAKER)?,
            share(STEREO_RIGHT_INPUT_CHANNEL, RIGHT_SPEAKER)?,
        ),
    };
    if channels == FileChannels::Mono && left == 0 && right == 0 {
        let center = checked_share(
            model,
            share(MONO_INPUT_CHANNEL, CENTER_SPEAKER).unwrap_or(0),
        )?;
        return Ok(center * CENTER_FOLD_DOWN_GAIN);
    }
    if left != right {
        return Err(MixError::UnequalChannelShares {
            model: model.form_key.clone(),
            left,
            right,
        });
    }
    checked_share(model, left)
}

fn checked_share(model: &SoundOutputModel, percent: i32) -> Result<f32, MixError> {
    if percent < 0 {
        return Err(MixError::NegativeChannelShare {
            model: model.form_key.clone(),
            percent,
        });
    }
    Ok(percent as f32 / PERCENT)
}

fn listener_position_gain() -> f32 {
    FULL_SHARE_AT_LISTENER
}

fn category_chain_db(
    descriptor: &SoundDescriptor,
    categories: &HashMap<String, SoundCategory>,
) -> Result<f32, MixError> {
    let mut key = descriptor
        .category
        .as_deref()
        .ok_or_else(|| MixError::NoCategory(descriptor.form_key.clone()))?;
    let mut visited = HashSet::new();
    let mut total = 0.0;
    loop {
        if !visited.insert(key) {
            return Err(MixError::CategoryCycle(key.to_string()));
        }
        let category = categories
            .get(key)
            .ok_or_else(|| MixError::UnknownCategory(key.to_string()))?;
        let multiplier = category
            .static_multiplier
            .ok_or_else(|| MixError::CategoryWithoutMultiplier(key.to_string()))?;
        if !multiplier.is_finite() || multiplier < 0.0 {
            return Err(MixError::InvalidMultiplier {
                category: key.to_string(),
                multiplier,
            });
        }
        total += amplitude_to_db(multiplier);
        match &category.parent {
            Some(parent) => key = parent,
            None => return Ok(total),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::sound_catalog::{DistanceAttenuation, OutputChannel};
    use crate::random::test_support::ScriptedRandom;

    const MIDDLE: f32 = 0.5;
    const TOLERANCE: f32 = 1e-4;

    fn descriptor() -> SoundDescriptor {
        SoundDescriptor {
            form_key: "step".to_string(),
            editor_id: None,
            descriptor_type: 0x1EEF_540A,
            base_descriptor: None,
            freq_shift_pct: 0,
            freq_variance_pct: 0,
            priority: 0,
            db_variance: 0,
            static_attenuation_centidb: 0,
            looping_flags: 0,
            category: Some("leaf".to_string()),
            output_model: Some("model".to_string()),
            sound_files: vec![],
            children: vec![],
            conditions: vec![],
        }
    }

    fn channel(speaker: &str, percent: i32) -> OutputChannel {
        OutputChannel {
            input_channel: 0,
            speaker: speaker.to_string(),
            percent,
        }
    }

    fn model(attenuation_db: f32, channels: Vec<OutputChannel>) -> SoundOutputModel {
        SoundOutputModel {
            form_key: "model".to_string(),
            editor_id: None,
            output_type: 1,
            static_attenuation_db: attenuation_db,
            channels,
            distance_attenuation: DistanceAttenuation::Absent,
        }
    }

    fn hrtf_model(attenuation_db: f32) -> SoundOutputModel {
        SoundOutputModel {
            output_type: OUTPUT_TYPE_USES_HRTF,
            ..model(attenuation_db, vec![])
        }
    }

    fn unity_model() -> SoundOutputModel {
        model(0.0, vec![channel("L", 100), channel("R", 100)])
    }

    fn category(key: &str, multiplier: Option<f32>, parent: Option<&str>) -> SoundCategory {
        SoundCategory {
            form_key: key.to_string(),
            editor_id: None,
            parent: parent.map(ToString::to_string),
            static_multiplier: multiplier,
            flags: 0,
        }
    }

    fn categories(entries: Vec<SoundCategory>) -> HashMap<String, SoundCategory> {
        entries
            .into_iter()
            .map(|entry| (entry.form_key.clone(), entry))
            .collect()
    }

    fn unity_categories() -> HashMap<String, SoundCategory> {
        categories(vec![category("leaf", Some(1.0), None)])
    }

    fn draw(
        descriptor: &SoundDescriptor,
        model: &SoundOutputModel,
        categories: &HashMap<String, SoundCategory>,
        units: &[f32],
    ) -> Result<LayerMix, MixError> {
        LayerMix::draw(
            descriptor,
            model,
            categories,
            FileChannels::Mono,
            &mut ScriptedRandom::new(&[], units),
        )
    }

    fn mix(descriptor: &SoundDescriptor, model: &SoundOutputModel) -> LayerMix {
        draw(descriptor, model, &unity_categories(), &[MIDDLE, MIDDLE]).unwrap()
    }

    fn mix_placed(
        descriptor: &SoundDescriptor,
        model: &SoundOutputModel,
        placement: SourcePlacement,
    ) -> Result<LayerMix, MixError> {
        LayerMix::draw_placed(
            descriptor,
            model,
            &unity_categories(),
            FileChannels::Mono,
            placement,
            &mut ScriptedRandom::new(&[], &[MIDDLE, MIDDLE]),
        )
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < TOLERANCE,
            "{actual} is not {expected}"
        );
    }

    #[test]
    fn a_positional_model_plays_at_the_listener_with_its_static_attenuation_only() {
        for (attenuation, expected) in [(0.0, 0.0), (3.0, -3.0)] {
            let result = mix_placed(
                &descriptor(),
                &hrtf_model(attenuation),
                SourcePlacement::AtListener,
            )
            .unwrap();
            assert_close(result.gain_db, expected);
        }
    }

    #[test]
    fn a_positional_model_without_the_listener_placement_is_an_error() {
        let result = mix_placed(&descriptor(), &hrtf_model(0.0), SourcePlacement::Speakers);
        assert!(matches!(
            result,
            Err(MixError::MissingChannel { speaker: "L", .. })
        ));
        let plain = draw(
            &descriptor(),
            &hrtf_model(0.0),
            &unity_categories(),
            &[MIDDLE, MIDDLE],
        );
        assert!(matches!(plain, Err(MixError::MissingChannel { .. })));
    }

    #[test]
    fn a_speaker_model_ignores_the_listener_placement() {
        let channels = || vec![channel("L", 50), channel("R", 50)];
        let result = mix_placed(
            &descriptor(),
            &model(2.0, channels()),
            SourcePlacement::AtListener,
        )
        .unwrap();
        assert_eq!(result, mix(&descriptor(), &model(2.0, channels())));
    }

    #[test]
    fn a_positional_model_mixes_like_a_full_share_speaker_model() {
        let positional =
            mix_placed(&descriptor(), &hrtf_model(2.0), SourcePlacement::AtListener).unwrap();
        let speakers = mix(
            &descriptor(),
            &model(2.0, vec![channel("L", 100), channel("R", 100)]),
        );
        assert_eq!(positional, speakers);
    }

    #[test]
    fn a_center_only_model_is_folded_into_the_front_pair_at_minus_three_decibels() {
        for (share, expected) in [(100, -3.0103), (50, -9.0309)] {
            let center_only = model(
                0.0,
                vec![channel("L", 0), channel("R", 0), channel("C", share)],
            );
            assert_close(mix(&descriptor(), &center_only).gain_db, expected);
        }
    }

    #[test]
    fn a_model_without_any_share_is_silent() {
        let silent = model(0.0, vec![channel("L", 0), channel("R", 0), channel("C", 0)]);
        assert_eq!(mix(&descriptor(), &silent).gain_db, f32::NEG_INFINITY);
    }

    #[test]
    fn a_negative_center_share_is_an_error() {
        let negative = model(
            0.0,
            vec![channel("L", 0), channel("R", 0), channel("C", -50)],
        );
        let result = draw(
            &descriptor(),
            &negative,
            &unity_categories(),
            &[MIDDLE, MIDDLE],
        );
        assert!(matches!(
            result,
            Err(MixError::NegativeChannelShare { percent: -50, .. })
        ));
    }

    #[test]
    fn a_center_does_not_make_up_for_one_missing_side() {
        let one_sided = model(
            0.0,
            vec![channel("L", 0), channel("R", 100), channel("C", 100)],
        );
        let result = draw(
            &descriptor(),
            &one_sided,
            &unity_categories(),
            &[MIDDLE, MIDDLE],
        );
        assert!(matches!(
            result,
            Err(MixError::UnequalChannelShares {
                left: 0,
                right: 100,
                ..
            })
        ));
    }

    #[test]
    fn a_model_with_its_own_left_and_right_shares_ignores_the_center() {
        let with_center = |center| {
            model(
                0.0,
                vec![channel("L", 75), channel("R", 75), channel("C", center)],
            )
        };
        for center in [75, 50] {
            let result = mix(&descriptor(), &with_center(center));
            assert_close(result.gain_db, -2.4988);
        }
    }

    #[test]
    fn a_speaker_model_without_channels_is_still_an_error() {
        let result = draw(
            &descriptor(),
            &model(0.0, vec![]),
            &unity_categories(),
            &[MIDDLE, MIDDLE],
        );
        assert!(matches!(
            result,
            Err(MixError::MissingChannel { speaker: "L", .. })
        ));
    }

    #[test]
    fn a_descriptor_without_adjustments_plays_unchanged() {
        let result = mix(&descriptor(), &unity_model());
        assert!((result.playback_rate - 1.0).abs() < 1e-12);
        assert_close(result.gain_db, 0.0);
    }

    #[test]
    fn frequency_shift_moves_the_rate_by_percent() {
        let shifted = SoundDescriptor {
            freq_shift_pct: -4,
            ..descriptor()
        };
        assert!((mix(&shifted, &unity_model()).playback_rate - 0.96).abs() < 1e-9);
    }

    #[test]
    fn frequency_variance_spans_shift_plus_minus_variance() {
        let varied = SoundDescriptor {
            freq_shift_pct: 5,
            freq_variance_pct: 10,
            ..descriptor()
        };
        let rate = |first_draw: f32| {
            draw(
                &varied,
                &unity_model(),
                &unity_categories(),
                &[first_draw, MIDDLE],
            )
            .unwrap()
            .playback_rate
        };
        assert!((rate(0.0) - 0.95).abs() < 1e-9);
        assert!((rate(MIDDLE) - 1.05).abs() < 1e-9);
        assert!((rate(0.999_999) - 1.15).abs() < 1e-4);
    }

    #[test]
    fn static_attenuation_lowers_the_gain_in_hundredths_of_a_db() {
        let attenuated = SoundDescriptor {
            static_attenuation_centidb: 450,
            ..descriptor()
        };
        assert_close(mix(&attenuated, &unity_model()).gain_db, -4.5);
    }

    #[test]
    fn db_variance_spans_plus_minus_the_variance() {
        let varied = SoundDescriptor {
            db_variance: 3,
            ..descriptor()
        };
        let gain = |second_draw: f32| {
            draw(
                &varied,
                &unity_model(),
                &unity_categories(),
                &[MIDDLE, second_draw],
            )
            .unwrap()
            .gain_db
        };
        assert_close(gain(0.0), -3.0);
        assert_close(gain(MIDDLE), 0.0);
        assert_close(gain(1.0), 3.0);
    }

    #[test]
    fn output_model_attenuation_lowers_the_gain() {
        let result = mix(
            &descriptor(),
            &model(1.76, vec![channel("L", 100), channel("R", 100)]),
        );
        assert_close(result.gain_db, -1.76);
    }

    #[test]
    fn equal_channel_shares_apply_as_a_percentage_gain() {
        let result = mix(
            &descriptor(),
            &model(0.0, vec![channel("L", 75), channel("R", 75)]),
        );
        assert_close(result.gain_db, 20.0 * 0.75_f32.log10());
    }

    #[test]
    fn a_mono_file_takes_input_channel_zero_only() {
        let other = OutputChannel {
            input_channel: 1,
            speaker: "L".to_string(),
            percent: 10,
        };
        let result = mix(
            &descriptor(),
            &model(0.0, vec![channel("L", 50), channel("R", 50), other]),
        );
        assert_close(result.gain_db, 20.0 * 0.5_f32.log10());
    }

    fn row(input_channel: u32, speaker: &str, percent: i32) -> OutputChannel {
        OutputChannel {
            input_channel,
            speaker: speaker.to_string(),
            percent,
        }
    }

    fn mix_of(
        descriptor: &SoundDescriptor,
        model: &SoundOutputModel,
        channels: FileChannels,
    ) -> Result<LayerMix, MixError> {
        LayerMix::steady(descriptor, model, &unity_categories(), channels)
    }

    /// The speaker model of the UI sounds as the game data states it: input channel 0 (a mono
    /// file) sends to the center speaker alone, channels 1 and 2 (a stereo file) send to the left
    /// and right speaker at full level.
    fn ui_model(static_attenuation_db: f32) -> SoundOutputModel {
        model(
            static_attenuation_db,
            vec![
                row(0, "C", 100),
                row(0, "L", 0),
                row(0, "R", 0),
                row(1, "L", 100),
                row(1, "R", 0),
                row(2, "L", 0),
                row(2, "R", 100),
            ],
        )
    }

    #[test]
    fn a_stereo_file_takes_input_channels_one_and_two_and_a_mono_file_channel_zero() {
        let distinct = model(
            0.0,
            vec![
                row(0, "L", 50),
                row(0, "R", 50),
                row(1, "L", 25),
                row(1, "R", 90),
                row(2, "L", 90),
                row(2, "R", 25),
            ],
        );

        assert_close(
            mix_of(&descriptor(), &distinct, FileChannels::Mono)
                .unwrap()
                .gain_db,
            20.0 * 0.5_f32.log10(),
        );
        assert_close(
            mix_of(&descriptor(), &distinct, FileChannels::Stereo)
                .unwrap()
                .gain_db,
            20.0 * 0.25_f32.log10(),
        );
    }

    #[test]
    fn a_stereo_file_is_not_folded_down_where_a_mono_file_is() {
        let mono = mix_of(&descriptor(), &ui_model(0.0), FileChannels::Mono).unwrap();
        let stereo = mix_of(&descriptor(), &ui_model(0.0), FileChannels::Stereo).unwrap();

        assert_close(mono.gain_db, -3.0103);
        assert_close(stereo.gain_db, 0.0);
    }

    #[test]
    fn a_stereo_ui_sound_reproduces_the_gain_measured_in_the_original() {
        const UI_SOUND_ATTENUATION_CENTIDB: i32 = 2291;
        const UI_MODEL_ATTENUATION_DB: f32 = 0.88;
        const MASTER_MULTIPLIER: f32 = 0.849_989;
        const MEASURED_DB: f32 = -25.22;
        const MEASUREMENT_TOLERANCE_DB: f32 = 0.05;
        let sound = SoundDescriptor {
            static_attenuation_centidb: UI_SOUND_ATTENUATION_CENTIDB,
            ..descriptor()
        };
        let chain = categories(vec![
            category("leaf", Some(1.0), Some("master")),
            category("master", Some(MASTER_MULTIPLIER), None),
        ]);
        let play = |channels| {
            LayerMix::steady(&sound, &ui_model(UI_MODEL_ATTENUATION_DB), &chain, channels)
                .unwrap()
                .gain_db
        };

        let expected = -22.91 - 0.88 + 20.0 * MASTER_MULTIPLIER.log10();
        assert_close(play(FileChannels::Stereo), expected);
        assert!((play(FileChannels::Stereo) - MEASURED_DB).abs() < MEASUREMENT_TOLERANCE_DB);
        assert_close(play(FileChannels::Mono), expected - 3.0103);
    }

    #[test]
    fn a_stereo_file_through_unequal_channel_rows_is_an_error() {
        let lopsided = model(0.0, vec![row(1, "L", 100), row(2, "R", 60)]);

        assert!(matches!(
            mix_of(&descriptor(), &lopsided, FileChannels::Stereo),
            Err(MixError::UnequalChannelShares {
                left: 100,
                right: 60,
                ..
            })
        ));
    }

    #[test]
    fn a_stereo_file_through_a_model_without_its_rows_is_an_error() {
        let mono_rows_only = model(0.0, vec![row(0, "L", 100), row(0, "R", 100)]);
        let right_row_missing = model(0.0, vec![row(1, "L", 100)]);

        assert!(matches!(
            mix_of(&descriptor(), &mono_rows_only, FileChannels::Stereo),
            Err(MixError::MissingChannel {
                input_channel: 1,
                speaker: "L",
                ..
            })
        ));
        assert!(matches!(
            mix_of(&descriptor(), &right_row_missing, FileChannels::Stereo),
            Err(MixError::MissingChannel {
                input_channel: 2,
                speaker: "R",
                ..
            })
        ));
    }

    #[test]
    fn a_stereo_file_at_the_listener_through_a_positional_model_plays_whole() {
        let result = LayerMix::draw_placed(
            &descriptor(),
            &hrtf_model(0.0),
            &unity_categories(),
            FileChannels::Stereo,
            SourcePlacement::AtListener,
            &mut ScriptedRandom::new(&[], &[MIDDLE, MIDDLE]),
        )
        .unwrap();

        assert_close(result.gain_db, 0.0);
    }

    #[test]
    fn only_mono_and_stereo_files_have_channel_rows() {
        assert_eq!(FileChannels::of(1), Ok(FileChannels::Mono));
        assert_eq!(FileChannels::of(2), Ok(FileChannels::Stereo));
        for count in [0, 3, 6] {
            assert_eq!(
                FileChannels::of(count),
                Err(MixError::UnsupportedChannelCount(count))
            );
        }
    }
    #[test]
    fn unequal_channel_shares_are_an_error() {
        let result = draw(
            &descriptor(),
            &model(0.0, vec![channel("L", 75), channel("R", 50)]),
            &unity_categories(),
            &[MIDDLE, MIDDLE],
        );
        assert!(matches!(
            result,
            Err(MixError::UnequalChannelShares {
                left: 75,
                right: 50,
                ..
            })
        ));
    }

    #[test]
    fn a_missing_speaker_share_is_an_error() {
        let result = draw(
            &descriptor(),
            &model(0.0, vec![channel("L", 75)]),
            &unity_categories(),
            &[MIDDLE, MIDDLE],
        );
        assert!(matches!(
            result,
            Err(MixError::MissingChannel { speaker: "R", .. })
        ));
    }

    #[test]
    fn the_category_chain_sums_its_multipliers_in_db_up_to_the_root() {
        let chain = categories(vec![
            category("leaf", Some(0.95), Some("mid")),
            category("mid", Some(0.5), Some("master")),
            category("master", Some(0.85), None),
        ]);
        let result = draw(&descriptor(), &unity_model(), &chain, &[MIDDLE, MIDDLE]).unwrap();
        assert_close(result.gain_db, 20.0 * (0.95_f32 * 0.5 * 0.85).log10());
    }

    #[test]
    fn every_term_adds_up_in_one_formula() {
        let full = SoundDescriptor {
            static_attenuation_centidb: 200,
            db_variance: 2,
            ..descriptor()
        };
        let chain = categories(vec![category("leaf", Some(0.5), None)]);
        let result = draw(
            &full,
            &model(1.0, vec![channel("L", 50), channel("R", 50)]),
            &chain,
            &[MIDDLE, 1.0],
        )
        .unwrap();
        let expected = -2.0 + 2.0 - 1.0 + 20.0 * 0.5_f32.log10() + 20.0 * 0.5_f32.log10();
        assert_close(result.gain_db, expected);
    }

    #[test]
    fn category_data_that_cannot_be_used_is_an_error() {
        let cases = [
            (
                categories(vec![category("leaf", None, None)]),
                MixError::CategoryWithoutMultiplier("leaf".to_string()),
            ),
            (
                categories(vec![category("leaf", Some(1.0), Some("gone"))]),
                MixError::UnknownCategory("gone".to_string()),
            ),
            (
                categories(vec![
                    category("leaf", Some(1.0), Some("other")),
                    category("other", Some(1.0), Some("leaf")),
                ]),
                MixError::CategoryCycle("leaf".to_string()),
            ),
            (
                categories(vec![category("leaf", Some(-1.0), None)]),
                MixError::InvalidMultiplier {
                    category: "leaf".to_string(),
                    multiplier: -1.0,
                },
            ),
        ];
        for (chain, expected) in cases {
            let result = draw(&descriptor(), &unity_model(), &chain, &[MIDDLE, MIDDLE]);
            assert_eq!(result, Err(expected));
        }
    }

    #[test]
    fn a_descriptor_without_a_category_is_an_error() {
        let orphan = SoundDescriptor {
            category: None,
            ..descriptor()
        };
        assert_eq!(
            draw(
                &orphan,
                &unity_model(),
                &unity_categories(),
                &[MIDDLE, MIDDLE]
            ),
            Err(MixError::NoCategory("step".to_string()))
        );
    }

    #[test]
    fn a_rate_that_is_not_positive_is_an_error() {
        let silent = SoundDescriptor {
            freq_shift_pct: -100,
            ..descriptor()
        };
        assert!(matches!(
            draw(
                &silent,
                &unity_model(),
                &unity_categories(),
                &[MIDDLE, MIDDLE]
            ),
            Err(MixError::InvalidPlaybackRate { .. })
        ));
    }

    fn varied_descriptor() -> SoundDescriptor {
        SoundDescriptor {
            freq_shift_pct: 5,
            freq_variance_pct: 10,
            db_variance: 6,
            static_attenuation_centidb: 200,
            ..descriptor()
        }
    }

    #[test]
    fn a_steady_sound_takes_the_frequency_shift_and_the_gains_and_none_of_the_variance() {
        let steady = LayerMix::steady(
            &varied_descriptor(),
            &unity_model(),
            &unity_categories(),
            FileChannels::Mono,
        )
        .unwrap();

        assert!((steady.playback_rate - 1.05).abs() < 1e-9);
        assert_close(steady.gain_db, -2.0);
    }

    #[test]
    fn a_steady_sound_is_the_middle_of_what_a_drawn_one_can_be() {
        let draws = &[MIDDLE, MIDDLE];
        let drawn = draw(
            &varied_descriptor(),
            &unity_model(),
            &unity_categories(),
            draws,
        )
        .unwrap();

        let steady = LayerMix::steady(
            &varied_descriptor(),
            &unity_model(),
            &unity_categories(),
            FileChannels::Mono,
        )
        .unwrap();

        assert!((steady.playback_rate - drawn.playback_rate).abs() < 1e-9);
        assert_close(steady.gain_db, drawn.gain_db);
    }

    #[test]
    fn a_steady_sound_whose_rate_is_not_positive_is_an_error() {
        let silent = SoundDescriptor {
            freq_shift_pct: -100,
            ..descriptor()
        };

        let result = LayerMix::steady(
            &silent,
            &unity_model(),
            &unity_categories(),
            FileChannels::Mono,
        );

        assert!(matches!(result, Err(MixError::InvalidPlaybackRate { .. })));
    }

    #[test]
    fn only_the_looping_type_bits_mark_a_descriptor_as_looping() {
        let flags = |value: u32| {
            is_looping(&SoundDescriptor {
                looping_flags: value,
                ..descriptor()
            })
        };
        assert!(!flags(0));
        assert!(!flags(0x0100), "the bit every footstep layer stores");
        assert!(flags(0x0800), "loop");
        assert!(flags(0x1000), "envelope fast");
        assert!(flags(0x2000), "envelope slow");
        assert!(flags(0x0900));
    }
}
