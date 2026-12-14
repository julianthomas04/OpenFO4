//! The category filters the movie's constructor pushes into `FilterInfoA`: each a text and a flag
//! mask. The header of a pane shows its filter's text; the sim lists the categories it shows.
//!
//! Which categories a filter shows is derived from the masks: the filter named for a category
//! (`$InventoryCategory<Name>`, the names of the Pip-Boy's inventory tabs and of
//! [`InventoryCategory`]) holds that category's flag, and a filter shows every category whose flag
//! shares a bit with its mask. The movie's first filter, `$INVENTORY` with every bit set,
//! therefore shows all of them.

use crate::sim::container_menu::{CategorySet, ContainerMenuRules, Pane};
use crate::sim::inventory::InventoryCategory;
use crate::ui_layout::{LiteralKey, NumberKey, UiLayout, UiLayoutError, key_check_fields};

/// How many filters the movie's filter table holds (`NUM_FILTERS`).
const FILTER_COUNT: usize = 8;
/// What the filter named for a category is named, before the category's name.
const CATEGORY_TEXT_PREFIX: &str = "$InventoryCategory";

/// The literals the filters and the headers are built from: the filter table, the filter each
/// pane starts on, the suffix that turns a filter into the player's own, the filter on which the
/// container's header shows the container's name, and the quantity menu's threshold.
pub struct FilterKeys {
    texts: LiteralKey,
    flags: LiteralKey,
    player_filter: LiteralKey,
    container_filter: LiteralKey,
    mine: LiteralKey,
    name_filter: LiteralKey,
    quantity_threshold: NumberKey,
}

key_check_fields!(FilterKeys {
    texts,
    flags,
    player_filter,
    container_filter,
    mine,
    name_filter,
    quantity_threshold,
});

impl FilterKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            texts: LiteralKey::texts(
                movie,
                "ContainerMenu.<init>#FilterInfoA.push(0).text",
                FILTER_COUNT,
            ),
            flags: LiteralKey::new(
                movie,
                "ContainerMenu.<init>#FilterInfoA.push(0).flag",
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
            quantity_threshold: NumberKey::new(
                movie,
                "Shared.AS3.QuantityMenu.INV_MAX_NUM_BEFORE_QUANTITY_MENU",
            ),
        }
    }

    /// The filters and their headers. Assumption, unmeasured, pending vanilla capture: the direct
    /// reading of the movie's `UpdateHeaderText`, the player's header the translation of its
    /// filter's text with the suffix appended, the container's its name while it is on the name
    /// filter, else its filter's translated text.
    pub fn resolve(&self, layout: &UiLayout) -> Result<Filters, UiLayoutError> {
        let texts = (0..FILTER_COUNT)
            .map(|index| layout.lit_string(&self.texts, index))
            .collect::<Result<Vec<_>, _>>()?;
        let masks = (0..FILTER_COUNT)
            .map(|index| layout.lit_whole(&self.flags, index))
            .collect::<Result<Vec<_>, _>>()?;
        let sets = category_sets(&texts, &masks).map_err(|reason| {
            UiLayoutError::unresolved(self.flags.movie, self.flags.path, reason)
        })?;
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
            if index < FILTER_COUNT {
                Ok(index)
            } else {
                Err(UiLayoutError::unresolved(
                    key.movie,
                    key.path,
                    format!("the start filter {index} is not one of the {FILTER_COUNT}"),
                ))
            }
        };
        Ok(Filters {
            headers,
            rules: ContainerMenuRules {
                filters: sets,
                start_filters: [start(&self.player_filter)?, start(&self.container_filter)?],
                quantity_threshold: layout.whole_constant(&self.quantity_threshold)?,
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
    pub fn header(&self, pane: Pane, filter: usize, name: &str) -> String {
        let Some(header) = self.headers.get(filter) else {
            tracing::error!("the container screen has no filter {filter}");
            return String::new();
        };
        match (pane, &header.container) {
            (Pane::Player, _) => header.player.clone(),
            (Pane::Container, ContainerHeader::Name) => name.to_owned(),
            (Pane::Container, ContainerHeader::Text(text)) => text.clone(),
        }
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
        assert_eq!(filters.header(Pane::Container, 0, "Test Bin"), "Test Bin");
        assert_eq!(filters.header(Pane::Container, 1, "Test Bin"), "GADGETS");
        assert_eq!(player_header_key("$TestFilter", "Mine"), "$TestFilterMine");
    }
}
