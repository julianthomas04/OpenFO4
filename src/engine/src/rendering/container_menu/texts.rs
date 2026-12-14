//! The texts the container screen builds in its code: the weight and caps line.

use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

/// The separator of the weight line and the strings of the change it appends: `$6` starts empty
/// and becomes the opening, then the sign and the closing follow the change.
pub struct WeightTextKeys {
    separator: LiteralKey,
    change_start: LiteralKey,
    change_parts: LiteralKey,
}

key_check_fields!(WeightTextKeys {
    separator,
    change_start,
    change_parts
});

impl WeightTextKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            separator: LiteralKey::texts(
                movie,
                "ContainerMenu.UpdateEncumbranceAndCaps#$2.toString()+",
                1,
            ),
            change_start: LiteralKey::texts(movie, "ContainerMenu.UpdateEncumbranceAndCaps#$6=", 2),
            change_parts: LiteralKey::texts(movie, "ContainerMenu.UpdateEncumbranceAndCaps#$6+", 2),
        }
    }

    pub fn resolve(&self, layout: &UiLayout) -> Result<WeightText, UiLayoutError> {
        Ok(WeightText {
            separator: layout.lit_string(&self.separator, 0)?,
            open: layout.lit_string(&self.change_start, 1)?,
            sign: layout.lit_string(&self.change_parts, 0)?,
            close: layout.lit_string(&self.change_parts, 1)?,
        })
    }
}

/// The weight line: what the player carries, the separator, what the player can carry, and the
/// gain a take of the selected stack would bring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightText {
    separator: String,
    open: String,
    sign: String,
    close: String,
}

impl WeightText {
    /// The line for `carried` of `capacity` with the `gain` of the selected stack. Assumption,
    /// unmeasured, pending vanilla capture: the direct reading of `UpdateEncumbranceAndCaps`,
    /// which appends opening, sign, gain and closing only while the gain is above zero, here the
    /// gain as shown; the gain
    /// is the weight of the stack the container's pane selects, shown as the line's weights are.
    pub fn text(&self, carried: f32, capacity: f32, gain: f32) -> String {
        let shown_gain = shown_weight(gain);
        let change = if shown_gain > 0 {
            format!("{}{}{shown_gain}{}", self.open, self.sign, self.close)
        } else {
            String::new()
        };
        format!(
            "{}{}{}{change}",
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

        assert_eq!(line.text(112.9, 200.0, 0.0), "112/200");
        assert_eq!(line.text(0.0, 87.5, 0.0), "0/87");
        assert_eq!(line.text(-3.0, 10.0, 0.0), "0/10");
    }

    fn line() -> WeightText {
        WeightText {
            separator: "/".to_owned(),
            open: " <".to_owned(),
            sign: "+".to_owned(),
            close: ">".to_owned(),
        }
    }

    #[test]
    fn a_gain_shows_after_the_capacity_only_while_it_is_above_zero() {
        let line = line();

        assert_eq!(line.text(12.0, 200.0, 7.9), "12/200 <+7>");
        assert_eq!(line.text(12.0, 200.0, 0.4), "12/200");
        assert_eq!(line.text(12.0, 200.0, 0.0), "12/200");
    }

    #[test]
    fn the_caps_line_is_the_number_held() {
        assert_eq!(caps_text(0), "0");
        assert_eq!(caps_text(1250), "1250");
    }
}
