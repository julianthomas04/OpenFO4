use std::collections::HashMap;

use super::definition::WeatherDef;
use super::error::WeatherLibraryError;
use super::frame::WindFrame;
use crate::assets::db::DbClient;
use crate::rendering::lighting::exterior_weather::{
    ClimateInfo, ExteriorWeatherError, load_worldspace_climate,
};
use crate::weather::{ClimateEntry, WeatherId, WeatherRollTable, WeatherTableError};

/// The climate of a worldspace with every weather it can pick.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherLibrary {
    climate_volatility: u8,
    entries: Vec<ClimateEntry>,
    weathers: Vec<WeatherDef>,
    initial: WeatherId,
}

impl WeatherLibrary {
    pub fn load(db: &DbClient, worldspace: &str) -> Result<Self, WeatherLibraryError> {
        let schema = db.schema();
        if !schema.weather_columns_present {
            return Err(ExteriorWeatherError::ColumnsMissing.into());
        }
        if !schema.weather_library_columns_present {
            return Err(WeatherLibraryError::SchemaOutdated);
        }
        let climate = load_worldspace_climate(db, worldspace)?;
        let volatility = load_volatility(db, &climate.name)?;
        Self::build(&climate, volatility, |key| {
            WeatherDef::load(db, key, &climate)
        })
    }

    /// The climate's raw volatility byte: how quickly the climate changes its weather.
    pub fn climate_volatility(&self) -> u8 {
        self.climate_volatility
    }

    pub fn entries(&self) -> &[ClimateEntry] {
        &self.entries
    }

    pub fn weathers(&self) -> &[WeatherDef] {
        &self.weathers
    }

    /// `None` for an id that is none of the weathers of the library.
    pub fn get(&self, id: WeatherId) -> Option<&WeatherDef> {
        self.weathers.get(id.index())
    }

    /// The weather of the library whose form is `form_key`, compared without regard to case;
    /// `None` for a weather the climate does not pick from.
    pub fn id_of(&self, form_key: &str) -> Option<WeatherId> {
        self.weathers
            .iter()
            .position(|weather| weather.form_key.eq_ignore_ascii_case(form_key))
            .map(WeatherId::new)
    }

    /// The most likely weather of the climate, the one the world starts on.
    pub fn initial(&self) -> WeatherId {
        self.initial
    }

    pub fn initial_weather(&self) -> &WeatherDef {
        &self.weathers[self.initial.index()]
    }

    /// The strongest wind that any blend of the weathers can make.
    pub fn wind_ceiling(&self) -> WindFrame {
        WindFrame::ceiling(
            self.weathers
                .iter()
                .map(|weather| WindFrame::of(&weather.wind)),
        )
    }

    /// What the weather cycle needs to roll between the weathers of the climate, in the order of
    /// [`weathers`](Self::weathers).
    pub fn roll_table(&self) -> Result<WeatherRollTable, WeatherTableError> {
        WeatherRollTable::new(
            self.climate_volatility,
            self.entries.clone(),
            self.weathers.iter().map(WeatherDef::roll_traits).collect(),
            self.initial,
        )
    }

    fn build(
        climate: &ClimateInfo,
        volatility: u8,
        mut load_weather: impl FnMut(&str) -> Result<WeatherDef, WeatherLibraryError>,
    ) -> Result<Self, WeatherLibraryError> {
        let mut weathers: Vec<WeatherDef> = Vec::new();
        let mut ids: HashMap<&str, WeatherId> = HashMap::new();
        let mut entries = Vec::with_capacity(climate.entries().len());
        for entry in climate.entries() {
            let id = if let Some(id) = ids.get(entry.weather.as_str()) {
                *id
            } else {
                let id = WeatherId::new(weathers.len());
                weathers.push(load_weather(&entry.weather)?);
                ids.insert(&entry.weather, id);
                id
            };
            entries.push(ClimateEntry {
                weather: id,
                chance: entry.chance,
            });
        }
        let initial = entries[climate.initial_index()].weather;
        Ok(Self {
            climate_volatility: volatility,
            entries,
            weathers,
            initial,
        })
    }
}

fn load_volatility(db: &DbClient, climate: &str) -> Result<u8, WeatherLibraryError> {
    let value = db
        .get_climate_volatility(climate)
        .map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => ExteriorWeatherError::ClimateNotFound {
                climate: climate.to_string(),
            }
            .into(),
            other => WeatherLibraryError::from(other),
        })?
        .ok_or_else(|| WeatherLibraryError::VolatilityMissing {
            climate: climate.to_string(),
        })?;
    checked_volatility(climate, value)
}

fn checked_volatility(climate: &str, value: i64) -> Result<u8, WeatherLibraryError> {
    u8::try_from(value).map_err(|_| WeatherLibraryError::VolatilityOutOfRange {
        climate: climate.to_string(),
        value,
    })
}

#[cfg(test)]
pub(super) mod fixtures {
    use super::*;

    /// A library of `weathers`, each entry as likely as the next; the first is the initial one.
    pub(in crate::rendering::weather) fn library_of(weathers: Vec<WeatherDef>) -> WeatherLibrary {
        let entries = (0..weathers.len())
            .map(|index| ClimateEntry {
                weather: WeatherId::new(index),
                chance: 1,
            })
            .collect();
        WeatherLibrary {
            climate_volatility: 0,
            entries,
            weathers,
            initial: WeatherId::new(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::library_of;
    use super::*;
    use crate::rendering::lighting::exterior_weather::fixtures::climate_with_entries;
    use crate::rendering::weather::definition::fixtures::weather_def;
    use crate::weather::WindParams;

    #[allow(
        clippy::unnecessary_wraps,
        reason = "it stands in for the database loader"
    )]
    fn load_fixture(key: &str) -> Result<WeatherDef, WeatherLibraryError> {
        Ok(weather_def(key))
    }

    fn build(entries: &str) -> Result<WeatherLibrary, WeatherLibraryError> {
        WeatherLibrary::build(&climate_with_entries(entries), 30, load_fixture)
    }

    const TWO_WEATHERS: &str = r#"[{"Weather":"A","Chance":10},{"Weather":"B","Chance":40}]"#;

    #[test]
    fn every_entry_gets_its_weather_and_chance() {
        let library = build(TWO_WEATHERS).unwrap();
        assert_eq!(library.climate_volatility(), 30);
        let chances: Vec<u32> = library.entries().iter().map(|entry| entry.chance).collect();
        assert_eq!(chances, [10, 40]);
        let keys: Vec<&str> = library
            .entries()
            .iter()
            .map(|entry| library.get(entry.weather).unwrap().form_key.as_str())
            .collect();
        assert_eq!(keys, ["A", "B"]);
    }

    #[test]
    fn a_weather_is_found_by_its_id_and_an_id_of_none_is_not() {
        let library = build(TWO_WEATHERS).unwrap();
        assert_eq!(library.get(WeatherId::new(1)).unwrap().form_key, "B");
        assert_eq!(library.get(WeatherId::new(2)), None);
    }

    #[test]
    fn a_weather_is_found_by_its_form_key_ignoring_case_and_an_unknown_key_is_not() {
        let library = build(TWO_WEATHERS).unwrap();
        assert_eq!(library.id_of("B"), Some(WeatherId::new(1)));
        assert_eq!(library.id_of("b"), Some(WeatherId::new(1)));
        assert_eq!(library.id_of("C"), None);
    }

    #[test]
    fn the_initial_weather_is_the_most_likely_entry() {
        let library = build(TWO_WEATHERS).unwrap();
        assert_eq!(library.initial_weather().form_key, "B");
    }

    #[test]
    fn among_equal_chances_the_first_listed_weather_is_initial() {
        let library = build(r#"[{"Weather":"A","Chance":5},{"Weather":"B","Chance":5}]"#).unwrap();
        assert_eq!(library.initial_weather().form_key, "A");
    }

    #[test]
    fn a_weather_listed_twice_is_loaded_once_and_shared_by_both_entries() {
        let mut loads = Vec::new();
        let library = WeatherLibrary::build(
            &climate_with_entries(
                r#"[{"Weather":"A","Chance":1},{"Weather":"B","Chance":2},{"Weather":"A","Chance":3}]"#,
            ),
            0,
            |key| {
                loads.push(key.to_owned());
                load_fixture(key)
            },
        )
        .unwrap();
        assert_eq!(loads, ["A", "B"]);
        assert_eq!(library.weathers().len(), 2);
        assert_eq!(library.entries().len(), 3);
        assert_eq!(library.entries()[0].weather, library.entries()[2].weather);
        assert_eq!(library.initial_weather().form_key, "A");
    }

    #[test]
    fn entries_gated_by_a_global_are_ignored_and_never_loaded() {
        let mut loads = Vec::new();
        let library = WeatherLibrary::build(
            &climate_with_entries(
                r#"[{"Weather":"A","Chance":50,"Global":"00FF:Fallout4.esm"},{"Weather":"B","Chance":10,"Global":null},{"Weather":"C","Chance":20}]"#,
            ),
            0,
            |key| {
                loads.push(key.to_owned());
                load_fixture(key)
            },
        )
        .unwrap();
        assert_eq!(loads, ["B", "C"]);
        assert_eq!(library.entries().len(), 2);
        assert_eq!(library.initial_weather().form_key, "C");
    }

    #[test]
    fn a_weather_that_fails_to_load_fails_the_library_with_its_error() {
        let error = WeatherLibrary::build(&climate_with_entries(TWO_WEATHERS), 0, |key| {
            if key == "B" {
                Err(ExteriorWeatherError::MissingField {
                    weather: key.to_owned(),
                    field: "data",
                }
                .into())
            } else {
                load_fixture(key)
            }
        })
        .unwrap_err();
        assert!(
            matches!(
                &error,
                WeatherLibraryError::Lighting(ExteriorWeatherError::MissingField { weather, .. })
                    if weather == "B"
            ),
            "{error:?}"
        );
    }

    #[test]
    fn the_roll_table_mirrors_the_climate_in_library_order() {
        let library = build(TWO_WEATHERS).unwrap();
        let table = library.roll_table().unwrap();
        assert_eq!(table.climate_volatility(), 30);
        assert_eq!(table.entries(), library.entries());
        assert_eq!(table.initial(), library.initial());
        for (index, def) in library.weathers().iter().enumerate() {
            assert_eq!(
                table.traits(WeatherId::new(index)),
                Some(&def.roll_traits())
            );
        }
    }

    #[test]
    fn a_climate_where_no_weather_has_a_chance_has_no_roll_table() {
        let library = build(r#"[{"Weather":"A","Chance":0},{"Weather":"B","Chance":0}]"#).unwrap();
        assert_eq!(library.roll_table(), Err(WeatherTableError::NoChance));
    }

    #[test]
    fn the_wind_ceiling_is_the_strongest_speed_and_turbulence_of_the_weathers() {
        let windy = |speed, turbulence| {
            let mut weather = weather_def("W");
            weather.wind = WindParams {
                speed,
                turbulence: Some(turbulence),
                direction_raw: 0,
                direction_range_raw: 0,
            };
            weather
        };
        let library = library_of(vec![windy(0.5, 0.1), windy(0.2, 0.9), windy(0.3, 0.3)]);
        let ceiling = library.wind_ceiling();
        assert_eq!((ceiling.speed, ceiling.turbulence), (0.5, 0.9));
    }

    #[test]
    fn volatility_is_a_raw_byte() {
        assert_eq!(checked_volatility("C", 0).unwrap(), 0);
        assert_eq!(checked_volatility("C", 175).unwrap(), 175);
        assert_eq!(checked_volatility("C", 255).unwrap(), 255);
        for value in [-1, 256, i64::MAX] {
            assert!(
                matches!(
                    checked_volatility("C", value),
                    Err(WeatherLibraryError::VolatilityOutOfRange { value: v, .. }) if v == value
                ),
                "{value}"
            );
        }
    }
}
