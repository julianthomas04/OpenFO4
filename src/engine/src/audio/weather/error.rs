use crate::audio::file_probe::SoundProbeError;
use crate::audio::sound_resolve::{LayersError, SoundError};
use crate::conditions::ConditionError;

#[derive(Debug, thiserror::Error)]
pub enum WeatherAudioError {
    #[error("cannot read the weather sound data: {0:#}")]
    Catalog(anyhow::Error),
    #[error(transparent)]
    Sound(#[from] SoundError),
    #[error("sound descriptor {0} contains itself")]
    Cycle(String),
    #[error(transparent)]
    Condition(#[from] ConditionError),
    #[error("weather {0} is not one of the weathers whose sounds were loaded")]
    UnknownWeather(usize),
    #[error(transparent)]
    Probe(#[from] SoundProbeError),
}

impl From<LayersError> for WeatherAudioError {
    fn from(error: LayersError) -> Self {
        match error {
            LayersError::Cycle(descriptor) => Self::Cycle(descriptor),
            LayersError::Condition(error) => Self::Condition(error),
            LayersError::Sound(error) => Self::Sound(error),
        }
    }
}
