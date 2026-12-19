//! Static definitions the Pip-Boy model is built from, loaded once from the database at startup.

use super::character::SpecialTexts;
use super::map::WorldMap;
use super::perks::PerkDefinition;
use crate::sim::inventory::ItemDefinition;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PipBoyCatalog {
    /// Every playable perk, chart and non-chart.
    pub perks: Vec<PerkDefinition>,
    pub items: Vec<ItemDefinition>,
    /// Name and description of each SPECIAL attribute.
    pub special_texts: SpecialTexts,
    /// The Commonwealth world map; `None` when the database lacks it.
    pub world_map: Option<WorldMap>,
}

impl PipBoyCatalog {
    /// Linear scan, called once per frame while an item is aimed and once per pickup or drop.
    pub fn item(&self, form_key: &str) -> Option<&ItemDefinition> {
        self.items.iter().find(|item| item.form_key == form_key)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::definition;
    use super::*;

    #[test]
    fn the_catalog_finds_an_item_by_form_key_and_misses_an_unknown_one() {
        let catalog = PipBoyCatalog {
            items: vec![
                definition("0AA001:Test.esm", "Flux Gizmo"),
                definition("0AA002:Test.esm", "Quill Sprocket"),
            ],
            ..PipBoyCatalog::default()
        };

        assert_eq!(
            catalog.item("0AA002:Test.esm").unwrap().name,
            "Quill Sprocket"
        );
        assert_eq!(catalog.item("0AA003:Test.esm"), None);
    }
}
