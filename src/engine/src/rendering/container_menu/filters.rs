//! The category filters the movie's constructor pushes into `FilterInfoA`, as many as its
//! `NUM_FILTERS`: each a text and a flag mask. The header of a pane shows its filter's text; the sim lists the categories it shows.
//!
//! Which categories a filter shows is derived from the masks: the filter named for a category
//! (`$InventoryCategory<Name>`, the names of the Pip-Boy's inventory tabs and of
//! [`InventoryCategory`]) holds that category's flag, and a filter shows every category whose flag
//! shares a bit with its mask. The movie's first filter, `$INVENTORY` with every bit set,
//! therefore shows all of them.

use crate::sim::container_menu::{CategorySet, ContainerMenuRules, Pane};
use crate::sim::inventory::InventoryCategory;
use crate::ui_layout::set_text::upper_case;
use crate::ui_layout::{
    Declaration, KeyCheck, LiteralKey, NumberKey, UiLayout, UiLayoutError, key_check_fields,
};

/// What the filter named for a category is named, before the category's name.
const CATEGORY_TEXT_PREFIX: &str = "$InventoryCategory";
/// How many entries the filter table declares for a synthesized layout, whose number constants
/// are all 1.
const DECLARED_FILTER_COUNT: usize = 1;

/// The filter table: a text and a flag mask for each of the movie's `NUM_FILTERS` filters.
struct FilterTableKeys {
    movie: &'static str,
    count: NumberKey,
    texts: &'static str,
    flags: &'static str,
}

impl FilterTableKeys {
    const fn of(movie: &'static str) -> Self {
        Self {
            movie,
            count: NumberKey::new(movie, "ContainerMenu.NUM_FILTERS"),
            texts: "ContainerMenu.<init>#FilterInfoA.push(0).text",
            flags: "ContainerMenu.<init>#FilterInfoA.push(0).flag",
        }
    }

    fn count(&self, layout: &UiLayout) -> Result<usize, UiLayoutError> {
        Ok(layout.whole_constant(&self.count)? as usize)
    }

    fn texts(&self, count: usize) -> LiteralKey {
        LiteralKey::texts(self.movie, self.texts, count)
    }

    fn flags(&self, count: usize) -> LiteralKey {
        LiteralKey::new(self.movie, self.flags, count)
    }
}

impl KeyCheck for FilterTableKeys {
    fn failures(&self, layout: &UiLayout) -> Vec<UiLayoutError> {
        match self.count(layout) {
            Ok(count) => {
                let mut failures = self.texts(count).failures(layout);
                failures.extend(self.flags(count).failures(layout));
                failures
            }
            Err(error) => vec![error],
        }
    }

    fn declare(&self, out: &mut Vec<Declaration>) {
        self.count.declare(out);
        self.texts(DECLARED_FILTER_COUNT).declare(out);
        self.flags(DECLARED_FILTER_COUNT).declare(out);
    }
}

/// The literals the filters and the headers are built from: the filter table, the filter each
/// pane starts on, the suffix that turns a filter into the player's own, the filter on which the
/// container's header shows the container's name, the quantity menu's threshold and the units
/// the item press moves of a stack it does not ask about, the only literal count it hands the
/// game's `transferItem`.
pub struct FilterKeys {
    table: FilterTableKeys,
    player_filter: LiteralKey,
    container_filter: LiteralKey,
    mine: LiteralKey,
    name_filter: LiteralKey,
    quantity_threshold: NumberKey,
    small_stack_units: LiteralKey,
}

key_check_fields!(FilterKeys {
    table,
    player_filter,
    container_filter,
    mine,
    name_filter,
    quantity_threshold,
    small_stack_units,
});

impl FilterKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            table: FilterTableKeys::of(movie),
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
            quantity_threshold: NumberKey::new(
                movie,
                "Shared.AS3.QuantityMenu.INV_MAX_NUM_BEFORE_QUANTITY_MENU",
            ),
            small_stack_units: LiteralKey::new(
                movie,
                "ContainerMenu.onItemPress#BGSCodeObj.transferItem(1)",
                1,
            ),
        }
    }

    /// The units a press moves of a stack it does not ask about; a count of none is refused.
    fn small_stack_units(&self, layout: &UiLayout) -> Result<u32, UiLayoutError> {
        let key = &self.small_stack_units;
        match layout.lit_whole(key, 0)? {
            0 => Err(UiLayoutError::unresolved(
                key.movie,
                key.path,
                "the item press moves no unit",
            )),
            units => Ok(units),
        }
    }

    /// The filters and their headers. Assumption, unmeasured, pending vanilla capture: the direct
    /// reading of the movie's `UpdateHeaderText`, the player's header the translation of its
    /// filter's text with the suffix appended, the container's its name while it is on the name
    /// filter, else its filter's translated text.
    pub fn resolve(&self, layout: &UiLayout) -> Result<Filters, UiLayoutError> {
        let count = self.table.count(layout)?;
        let (texts_key, flags_key) = (self.table.texts(count), self.table.flags(count));
        let texts = (0..count)
            .map(|index| layout.lit_string(&texts_key, index))
            .collect::<Result<Vec<_>, _>>()?;
        let masks = (0..count)
            .map(|index| layout.lit_whole(&flags_key, index))
            .collect::<Result<Vec<_>, _>>()?;
        let sets = category_sets(&texts, &masks)
            .map_err(|reason| UiLayoutError::unresolved(flags_key.movie, flags_key.path, reason))?;
        let mine = layout.lit_string(&self.mine, 0)?;
        let name_filter = layout.lit_whole(&self.name_filter, 0)? as usize;
        let headers = texts
            .iter()
            .enumerate()
            .map(|(index, text)| {
                Ok(FilterHeader {
                    player: layout.translate_text(&player_header_key(text, &mine))?,
                    container: if index == name_filter {
                        ContainerHeader::Name
                    } else {
                        ContainerHeader::Text(layout.translate_text(text)?)
                    },
                })
            })
            .collect::<Result<Vec<_>, UiLayoutError>>()?;
        let start = |key: &LiteralKey| -> Result<usize, UiLayoutError> {
            let index = layout.lit_whole(key, 0)? as usize;
            if index < count {
                Ok(index)
            } else {
                Err(UiLayoutError::unresolved(
                    key.movie,
                    key.path,
                    format!("the start filter {index} is not one of the {count}"),
                ))
            }
        };
        Ok(Filters {
            headers,
            rules: ContainerMenuRules {
                filters: sets,
                start_filters: [start(&self.player_filter)?, start(&self.container_filter)?],
                quantity_threshold: layout.whole_constant(&self.quantity_threshold)?,
                small_stack_units: self.small_stack_units(layout)?,
            },
        })
    }
}

/// What each filter shows, derived from the masks as the module comment says; an error names what
/// the table lacks for the derivation.
fn category_sets(texts: &[String], masks: &[u32]) -> Result<Vec<CategorySet>, String> {
    let flags = InventoryCategory::ALL
        .into_iter()
        .map(|category| {
            let text = format!("{CATEGORY_TEXT_PREFIX}{category:?}");
            let index = texts
                .iter()
                .position(|candidate| *candidate == text)
                .ok_or_else(|| format!("no filter is named {text}"))?;
            let mask = masks[index];
            if mask.is_power_of_two() {
                Ok((category, mask))
            } else {
                Err(format!(
                    "the filter {text} has the mask {mask:#X}, not one flag"
                ))
            }
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(masks
        .iter()
        .map(|mask| {
            CategorySet::of(
                flags
                    .iter()
                    .filter(|(_, flag)| mask & flag != 0)
                    .map(|(category, _)| *category),
            )
        })
        .collect())
}

/// The translation key of the player's header: the filter's text with the suffix appended.
fn player_header_key(filter: &str, suffix: &str) -> String {
    format!("{filter}{suffix}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ContainerHeader {
    /// The container's own name.
    Name,
    Text(String),
}

/// The two headers of one filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterHeader {
    player: String,
    container: ContainerHeader,
}

/// The filters: their headers, and what the sim needs of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filters {
    headers: Vec<FilterHeader>,
    pub rules: ContainerMenuRules,
}

impl Filters {
    /// The header of `pane` on the filter `filter`, for a container named `name`. Assumption,
    /// unmeasured, pending vanilla capture: a container whose record has no name, `name` empty,
    /// shows an empty header on the name filter.
    ///
    /// Upper case. (b) Measured in the original, job `20261214-1809-cl_xfer_click`, frames
    /// `nav_open` and `nav_c_01`: the container's header reads `FILE CABINET`. No data in the
    /// layout document decides it: the header's `SetText` call has no upper-case argument literal
    /// and the movie has no `toUpperCase` call, so this follows the quick-loot header, whose
    /// `SetText` literal upper-cases the name.
    pub fn header(&self, pane: Pane, filter: usize, name: &str) -> String {
        let Some(header) = self.headers.get(filter) else {
            tracing::error!("the container screen has no filter {filter}");
            return String::new();
        };
        let shown = match (pane, &header.container) {
            (Pane::Player, _) => &header.player,
            (Pane::Container, ContainerHeader::Name) => name,
            (Pane::Container, ContainerHeader::Text(text)) => text,
        };
        upper_case(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts() -> Vec<String> {
        [
            "$TestAll",
            "$InventoryCategoryWeapons",
            "$InventoryCategoryApparel",
            "$InventoryCategoryAid",
            "$InventoryCategoryMisc",
            "$InventoryCategoryJunk",
            "$InventoryCategoryMods",
            "$InventoryCategoryAmmo",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    #[test]
    fn a_mask_with_every_bit_shows_every_category_and_a_category_mask_its_own() {
        let masks = [u32::MAX, 2, 4, 8, 512, 1024, 2048, 4096];

        let sets = category_sets(&texts(), &masks).unwrap();

        assert_eq!(sets[0], CategorySet::ALL);
        assert_eq!(sets[1], CategorySet::of([InventoryCategory::Weapons]));
        assert_eq!(sets[5], CategorySet::of([InventoryCategory::Junk]));
        assert_eq!(sets[7], CategorySet::of([InventoryCategory::Ammo]));
    }

    #[test]
    fn a_mask_of_two_flags_shows_both_categories() {
        let masks = [2 | 4096, 2, 4, 8, 512, 1024, 2048, 4096];

        let sets = category_sets(&texts(), &masks).unwrap();

        assert_eq!(
            sets[0],
            CategorySet::of([InventoryCategory::Weapons, InventoryCategory::Ammo])
        );
    }

    #[test]
    fn a_category_without_its_own_filter_or_flag_is_an_error() {
        let mut missing = texts();
        missing[3] = "$TestOther".to_owned();
        let masks = [u32::MAX, 2, 4, 8, 512, 1024, 2048, 4096];
        assert!(category_sets(&missing, &masks).unwrap_err().contains("Aid"));

        let shared = [u32::MAX, 2 | 4, 4, 8, 512, 1024, 2048, 4096];
        assert!(
            category_sets(&texts(), &shared)
                .unwrap_err()
                .contains("Weapons")
        );
    }

    #[test]
    fn the_players_header_is_its_own_and_the_container_header_is_the_name_on_the_name_filter() {
        let filters = Filters {
            headers: vec![
                FilterHeader {
                    player: "MY THINGS".to_owned(),
                    container: ContainerHeader::Name,
                },
                FilterHeader {
                    player: "MY GADGETS".to_owned(),
                    container: ContainerHeader::Text("GADGETS".to_owned()),
                },
            ],
            rules: ContainerMenuRules::default(),
        };

        assert_eq!(filters.header(Pane::Player, 0, "Test Bin"), "MY THINGS");
        assert_eq!(filters.header(Pane::Container, 0, "Test Bin"), "TEST BIN");
        assert_eq!(filters.header(Pane::Container, 1, "Test Bin"), "GADGETS");
        assert_eq!(player_header_key("$TestFilter", "Mine"), "$TestFilterMine");
    }

    #[test]
    fn an_item_press_that_moves_no_unit_is_refused() {
        let keys = FilterKeys::of("Fixture");
        let layout_with = |units: u32| {
            crate::ui_layout::test_support::synthesized_layout(
                &[&keys.small_stack_units],
                &[(
                    "Fixture",
                    serde_json::json!({
                        "literals": { (keys.small_stack_units.path): { "values": [units] } }
                    }),
                )],
            )
        };

        assert_eq!(keys.small_stack_units(&layout_with(1)).unwrap(), 1);
        let error = keys.small_stack_units(&layout_with(0)).unwrap_err();
        assert!(error.to_string().contains("no unit"), "{error}");
    }

    /// The installed movie asks how many above 5 units and moves 1 unit of a smaller stack, the
    /// counts the original was measured to follow on the player's pane.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_movie_asks_above_five_units_and_moves_one_of_a_smaller_stack() {
        let layout = crate::ui_layout::test_support::installed_layout();

        let rules = FilterKeys::of(super::super::layout::MOVIE)
            .resolve(&layout)
            .unwrap()
            .rules;

        assert_eq!((rules.quantity_threshold, rules.small_stack_units), (5, 1));
    }
}
