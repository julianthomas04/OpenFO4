//! A script forcing the sky weather: the weather form it names, as the weather cycle's edit.

use super::library::WeatherLibrary;
use crate::papyrus::LOG_TARGET;
use crate::sim::commands::WeatherEdit;
use crate::sim::{SimCommand, SimWorld};
use crate::utils::warn_once;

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

/// A script forced the sky weather to weather: the world's weather becomes it, or the refusal is
/// logged. The cycle has no hold, so `hold` (`abOverride`) is a known difference: the weather
/// is forced and the next roll may change it.
pub fn apply_force(
    library: Option<&WeatherLibrary>,
    sim: &mut SimWorld,
    weather: &str,
    hold: bool,
) {
    if hold {
        warn_once("force-weather-hold", || {
            "Weather.ForceActive(abOverride = true) forces the weather but does not hold it: the weather cycle has no hold, so the next roll may change it".to_owned()
        });
    }
    match force_edit(library, weather) {
        Ok(edit) => {
            tracing::info!(target: LOG_TARGET, "ForceActive: {weather} is the weather now");
            sim.apply(SimCommand::SetWeather(edit));
        }
        Err(error) => tracing::warn!(target: LOG_TARGET, "ForceActive on {weather}: {error}"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::weather::definition::fixtures::weather_def;
    use crate::rendering::weather::library::fixtures::library_of;
    use crate::weather::WeatherId;

    /// A world whose cycle starts on the first of the weathers.
    fn world_on_weather_a(library: &WeatherLibrary) -> SimWorld {
        let mut sim = crate::sim::test_world::flat_world();
        sim.install_weather(library.roll_table().unwrap(), 1);
        sim
    }

    fn current(sim: &SimWorld) -> WeatherId {
        sim.weather_snapshot().unwrap().current
    }

    #[test]
    fn forcing_a_weather_of_the_climate_makes_it_the_worlds_weather_with_or_without_the_hold() {
        for hold in [false, true] {
            let library = library_of(vec![weather_def("A"), weather_def("B")]);
            let mut sim = world_on_weather_a(&library);
            assert_eq!(current(&sim), WeatherId::new(0));

            apply_force(Some(&library), &mut sim, "B", hold);

            assert_eq!(current(&sim), WeatherId::new(1), "hold {hold}");
            assert_eq!(sim.weather_snapshot().unwrap().previous, None);
        }
    }

    #[test]
    fn forcing_a_weather_the_climate_lacks_or_without_a_library_leaves_the_weather_alone() {
        let library = library_of(vec![weather_def("A"), weather_def("B")]);
        let mut sim = world_on_weather_a(&library);

        apply_force(Some(&library), &mut sim, "Z", false);
        apply_force(None, &mut sim, "B", false);

        assert_eq!(current(&sim), WeatherId::new(0));
    }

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
