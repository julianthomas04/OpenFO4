//! The texts the container screen builds in its code: the two pane headers and the weight line.

use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

/// How many category filters the movie's filter table holds (`NUM_FILTERS`).
const FILTER_COUNT: usize = 8;

/// The literals the headers are built from: the filter table, the filter each pane starts on,
/// the suffix that turns a filter into the player's own, and the filter on which the container's
/// header shows the container's name.
pub struct HeaderTextsKeys {
    filters: LiteralKey,
    player_filter: LiteralKey,
    container_filter: LiteralKey,
    mine: LiteralKey,
    name_filter: LiteralKey,
}

key_check_fields!(HeaderTextsKeys {
    filters,
    player_filter,
    container_filter,
    mine,
    name_filter,
});

impl HeaderTextsKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            filters: LiteralKey::texts(
                movie,
                "ContainerMenu.<init>#FilterInfoA.push(0).text",
                FILTER_COUNT,
            ),
            player_filter: LiteralKey::new(movie, "ContainerMenu.<init>#uiPlayerFilterIndex=", 1),
            container_filter: LiteralKey::new(
                movie,
                "ContainerMenu.<init>#uiContainerFilterIndex=",
                1,
            ),
            mine: LiteralKey::texts(
                movie,
                "ContainerMenu.UpdateHeaderText#FilterInfoA[uiPlayerFilterIndex].text+",
                1,
            ),
            name_filter: LiteralKey::new(
                movie,
                "ContainerMenu.UpdateHeaderText#uiContainerFilterIndex==",
                1,
            ),
        }
    }

    /// The headers on the filters both panes start on. Assumption, unmeasured, pending vanilla
    /// capture: the direct reading of the movie's `UpdateHeaderText`, the player's header the
    /// translation of its filter's text with the suffix appended, the container's its name while
    /// it is on the name filter, else its filter's translated text. Filter cycling is not built
    /// yet, so the panes stay on the filters they start on.
    pub fn resolve(&self, layout: &UiLayout) -> Result<HeaderTexts, UiLayoutError> {
        let filter_text = |index_key: &LiteralKey| -> Result<String, UiLayoutError> {
            let index = layout.lit_whole(index_key, 0)? as usize;
            layout.lit_string(&self.filters, index)
        };
        let player_key = player_header_key(
            &filter_text(&self.player_filter)?,
            &layout.lit_string(&self.mine, 0)?,
        );
        let container_index = layout.lit_whole(&self.container_filter, 0)?;
        let container = if container_index == layout.lit_whole(&self.name_filter, 0)? {
            ContainerHeader::Name
        } else {
            ContainerHeader::Filter(layout.translate_text(&filter_text(&self.container_filter)?)?)
        };
        Ok(HeaderTexts {
            player: layout.translate_text(&player_key)?,
            container,
        })
    }
}

/// The translation key of the player's header: the filter's text with the suffix appended.
fn player_header_key(filter: &str, suffix: &str) -> String {
    format!("{filter}{suffix}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ContainerHeader {
    /// The container's own name.
    Name,
    Filter(String),
}

/// The two headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderTexts {
    pub player: String,
    container: ContainerHeader,
}

impl HeaderTexts {
    /// The container pane's header for a container named `name`.
    pub fn container(&self, name: &str) -> String {
        match &self.container {
            ContainerHeader::Name => name.to_owned(),
            ContainerHeader::Filter(text) => text.clone(),
        }
    }
}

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

/// The weight line: what the player carries, the separator, what the player can carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightText {
    separator: String,
}

impl WeightText {
    /// The line for `carried` of `capacity`. The suffix the movie appends while a transfer would
    /// change the weight is not built yet.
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
    fn the_players_header_key_is_the_filter_text_with_the_suffix() {
        assert_eq!(player_header_key("$TestFilter", "Mine"), "$TestFilterMine");
    }

    #[test]
    fn the_container_header_is_the_name_on_the_name_filter_else_the_filter_text() {
        let on_name = HeaderTexts {
            player: "MY THINGS".to_owned(),
            container: ContainerHeader::Name,
        };
        let on_filter = HeaderTexts {
            container: ContainerHeader::Filter("GADGETS".to_owned()),
            ..on_name.clone()
        };

        assert_eq!(on_name.container("Test Bin"), "Test Bin");
        assert_eq!(on_filter.container("Test Bin"), "GADGETS");
    }

    #[test]
    fn the_weight_line_shows_whole_units_rounded_down_around_the_separator() {
        let line = WeightText {
            separator: "/".to_owned(),
        };

        assert_eq!(line.text(112.9, 200.0), "112/200");
        assert_eq!(line.text(0.0, 87.5), "0/87");
        assert_eq!(line.text(-3.0, 10.0), "0/10");
    }

    #[test]
    fn the_caps_line_is_the_number_held() {
        assert_eq!(caps_text(0), "0");
        assert_eq!(caps_text(1250), "1250");
    }
}
