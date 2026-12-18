//! A script forcing the sky weather: the weather form it names, as the weather cycle's edit.

use super::library::WeatherLibrary;
use crate::sim::commands::WeatherEdit;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ForceWeatherError {
    #[error("the world has no weather library")]
    NoLibrary,
    #[error("{0} is no weather of the climate, so the cycle cannot show it")]
    NotInClimate(String),
}

/// The edit that makes the weather `form_key` the weather at once.
pub fn force_edit(
    library: Option<&WeatherLibrary>,
    form_key: &str,
) -> Result<WeatherEdit, ForceWeatherError> {
    let library = library.ok_or(ForceWeatherError::NoLibrary)?;
    library
        .id_of(form_key)
        .map(WeatherEdit::Force)
        .ok_or_else(|| ForceWeatherError::NotInClimate(form_key.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::weather::definition::fixtures::weather_def;
    use crate::rendering::weather::library::fixtures::library_of;
    use crate::weather::WeatherId;

    #[test]
    fn a_weather_of_the_climate_is_forced_by_its_id() {
        let library = library_of(vec![weather_def("A"), weather_def("B")]);

        assert_eq!(
            force_edit(Some(&library), "B"),
            Ok(WeatherEdit::Force(WeatherId::new(1)))
        );
    }

    #[test]
    fn a_weather_the_climate_does_not_pick_from_is_refused_by_name() {
        let library = library_of(vec![weather_def("A")]);

        assert_eq!(
            force_edit(Some(&library), "Z"),
            Err(ForceWeatherError::NotInClimate("Z".to_owned()))
        );
    }

    #[test]
    fn a_world_without_a_library_refuses_every_weather() {
        assert_eq!(force_edit(None, "A"), Err(ForceWeatherError::NoLibrary));
    }
}
