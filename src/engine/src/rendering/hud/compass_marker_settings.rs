//! Where and how large the compass draws its marker icons: the original engine's settings
//! `fCompMarkerY` and `fCompMarkerHeight` (`[Interface]`). No game INI sets them; the original
//! takes them from built-in defaults, carried here, and a game INI that sets one overrides it.

use crate::assets::ini::{GameIni, IniError, IniKey};

const MARKER_Y: IniKey = IniKey::new("Interface", "fCompMarkerY");
const MARKER_HEIGHT: IniKey = IniKey::new("Interface", "fCompMarkerHeight");

/// The original's built-in `fCompMarkerY:Interface`, in stage pixels (y down): read back as
/// -3.00 with `getinisetting` in the running game in the vanilla capture job
/// `20261214-0057-hud_compass_strip`. The drawn icons' bottom edge measured at stage 657.0, 3.0
/// above the compass baseline at 660, which fits the reading as an offset from the baseline;
/// numerically close only, a run with the setting changed would confirm it.
const DEFAULT_MARKER_Y: f32 = -3.0;

/// The original's built-in `fCompMarkerHeight:Interface`, in stage pixels: read back as 18.00
/// with `getinisetting` in the same capture job. Scaling a marker symbol's bounds to this height
/// reproduces both icons measured there (Vault 111 and Sanctuary Hills, both drawn 16 stage
/// pixels tall); the competing reading "the drawn art is 16 stage pixels tall" fits them as well
/// and is not yet excluded.
const DEFAULT_MARKER_HEIGHT: f32 = 18.0;

/// Only [`Self::from_ini`] builds one: `y` is finite and `height` finite and above 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompassMarkerSettings {
    y: f32,
    height: f32,
}

impl CompassMarkerSettings {
    /// A setting no INI sets takes its built-in default, with a note in the log; one that is set
    /// must be a finite number, the height above 0.
    pub fn from_ini(ini: &GameIni) -> Result<Self, IniError> {
        let y = ini.optional_valid::<f32>(MARKER_Y, "a finite number", |y| y.is_finite())?;
        Ok(Self {
            y: or_default(y, MARKER_Y, DEFAULT_MARKER_Y),
            height: or_default(
                ini.optional_positive(MARKER_HEIGHT)?,
                MARKER_HEIGHT,
                DEFAULT_MARKER_HEIGHT,
            ),
        })
    }

    /// How far below the compass baseline an icon's bottom edge sits, in stage pixels; negative
    /// is above.
    pub const fn y(&self) -> f32 {
        self.y
    }

    /// The height a marker symbol's bounds are scaled to, in stage pixels.
    pub const fn height(&self) -> f32 {
        self.height
    }

    /// The settings at the original's built-in defaults.
    #[cfg(test)]
    pub const fn original() -> Self {
        Self {
            y: DEFAULT_MARKER_Y,
            height: DEFAULT_MARKER_HEIGHT,
        }
    }
}

fn or_default(read: Option<f32>, key: IniKey, default: f32) -> f32 {
    read.unwrap_or_else(|| {
        tracing::info!(
            "{} is not set in any game INI; the original's built-in default {default} applies",
            key.name
        );
        default
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<CompassMarkerSettings, IniError> {
        CompassMarkerSettings::from_ini(&GameIni::from_texts([text]))
    }

    #[test]
    fn without_the_keys_the_built_in_defaults_apply() {
        assert_eq!(
            read("[Interface]\nbShowCompass=1\n").unwrap(),
            CompassMarkerSettings::original()
        );
    }

    #[test]
    fn a_key_an_ini_sets_wins_over_the_default() {
        let settings = read("[Interface]\nfCompMarkerY=-10\nfCompMarkerHeight=24\n").unwrap();
        assert!((settings.y() + 10.0).abs() < 1e-6);
        assert!((settings.height() - 24.0).abs() < 1e-6);
    }

    #[test]
    fn a_set_value_that_is_not_usable_is_an_error_naming_the_key() {
        for (text, key) in [
            ("[Interface]\nfCompMarkerY=up\n", "fCompMarkerY"),
            ("[Interface]\nfCompMarkerY=inf\n", "fCompMarkerY"),
            ("[Interface]\nfCompMarkerHeight=0\n", "fCompMarkerHeight"),
            ("[Interface]\nfCompMarkerHeight=-18\n", "fCompMarkerHeight"),
        ] {
            let error = read(text).unwrap_err();
            assert!(error.to_string().contains(key), "{text}: {error}");
        }
    }
}
