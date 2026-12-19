//! The texts the container screen builds in its code: the weight and caps line.

use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

/// The separator of the weight line.
pub struct WeightTextKeys {
    separator: LiteralKey,
}

key_check_fields!(WeightTextKeys { separator });

impl WeightTextKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            separator: LiteralKey::texts(
                movie,
                "ContainerMenu.UpdateEncumbranceAndCaps#$2.toString()+",
                1,
            ),
        }
    }

    pub fn resolve(&self, layout: &UiLayout) -> Result<WeightText, UiLayoutError> {
        Ok(WeightText {
            separator: layout.lit_string(&self.separator, 0)?,
        })
    }
}

/// The weight line: what the player carries, the separator, and what the player can carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightText {
    separator: String,
}

impl WeightText {
    pub fn text(&self, carried: f32, capacity: f32) -> String {
        format!(
            "{}{}{}",
            shown_weight(carried),
            self.separator,
            shown_weight(capacity)
        )
    }
}

/// A weight as the line shows it. Assumption, unmeasured, pending vanilla capture: whole units,
/// rounded down, as the Pip-Boy's own weight line floors them in its code.
fn shown_weight(weight: f32) -> u32 {
    weight.max(0.0).floor() as u32
}

/// The caps line: the number held.
pub fn caps_text(caps: u32) -> String {
    caps.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_weight_line_shows_whole_units_rounded_down_around_the_separator() {
        let line = line();

        assert_eq!(line.text(112.9, 200.0), "112/200");
        assert_eq!(line.text(0.0, 87.5), "0/87");
        assert_eq!(line.text(-3.0, 10.0), "0/10");
    }

    fn line() -> WeightText {
        WeightText {
            separator: "/".to_owned(),
        }
    }

    #[test]
    fn the_caps_line_is_the_number_held() {
        assert_eq!(caps_text(0), "0");
        assert_eq!(caps_text(1250), "1250");
    }
}
