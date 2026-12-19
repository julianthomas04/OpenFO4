//! DEV ONLY: `OPENFO4_DEV_EQUIP=<form key>[,<form key>...]` puts one unit of each named item
//! into the player's inventory at start-up and equips it, weapons and armor alike, so a
//! screenshot launch shows a carried weapon or worn armor without playing to it. It is a
//! development aid and not part of the game: nothing in the game sets it.

use super::SimWorld;
use super::inventory::InventoryError;
use super::pipboy::{PipBoyAction, PipBoyActionError};

pub const DEV_EQUIP_ENV: &str = "OPENFO4_DEV_EQUIP";

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum DevEquipError {
    #[error("{DEV_EQUIP_ENV} names no item; expected form keys separated by commas")]
    Empty,
    #[error("{DEV_EQUIP_ENV}={0:?} has an empty entry between commas")]
    EmptyEntry(String),
    #[error("{DEV_EQUIP_ENV}: item {form_key} has no catalog entry")]
    UnknownItem { form_key: String },
    #[error("{DEV_EQUIP_ENV}: cannot add {form_key}: {source}")]
    Add {
        form_key: String,
        source: InventoryError,
    },
    #[error("{DEV_EQUIP_ENV}: cannot equip {form_key}: {source}")]
    Equip {
        form_key: String,
        source: PipBoyActionError,
    },
}

/// The form keys of an `OPENFO4_DEV_EQUIP` value, in order, surrounding spaces dropped.
pub fn parse_dev_equip(text: &str) -> Result<Vec<String>, DevEquipError> {
    if text.trim().is_empty() {
        return Err(DevEquipError::Empty);
    }
    text.split(',')
        .map(|entry| {
            let entry = entry.trim();
            if entry.is_empty() {
                Err(DevEquipError::EmptyEntry(text.to_owned()))
            } else {
                Ok(entry.to_owned())
            }
        })
        .collect()
}

/// The items `OPENFO4_DEV_EQUIP` names; `None` when it is unset.
pub fn dev_equip_from_env() -> Result<Option<Vec<String>>, DevEquipError> {
    crate::utils::optional_env_var(DEV_EQUIP_ENV)
        .map(|text| parse_dev_equip(&text))
        .transpose()
}

impl SimWorld {
    /// Adds one unit of each item and equips it; a later item displaces an earlier one of the
    /// same kind (a second weapon, or armor of the same slot), as equipping it in the Pip-Boy
    /// would. Stops at the first item that cannot be added or equipped.
    pub fn dev_equip(&mut self, form_keys: &[String]) -> Result<(), DevEquipError> {
        for form_key in form_keys {
            let definition =
                self.pipboy
                    .catalog
                    .item(form_key)
                    .ok_or_else(|| DevEquipError::UnknownItem {
                        form_key: form_key.clone(),
                    })?;
            let id = self
                .pipboy
                .inventory
                .add_units(definition, 1)
                .map_err(|source| DevEquipError::Add {
                    form_key: form_key.clone(),
                    source,
                })?;
            self.pipboy
                .apply(PipBoyAction::Equip(id))
                .map_err(|source| DevEquipError::Equip {
                    form_key: form_key.clone(),
                    source,
                })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::inventory::InventoryCategory;
    use super::super::inventory::{
        ApparelStats, DamageType, DamageValue, ItemDetails, WeaponStats,
    };
    use super::super::inventory::{ItemDefinition, ItemKind};
    use super::super::pipboy::PipBoyCatalog;
    use super::super::test_world::flat_world;
    use super::*;

    fn definition(
        form_key: &str,
        category: InventoryCategory,
        details: ItemDetails,
    ) -> ItemDefinition {
        ItemDefinition {
            form_key: form_key.to_owned(),
            kind: ItemKind::Misc,
            editor_id: None,
            name: form_key.to_owned(),
            category,
            weight: 1.0,
            value: 1,
            details,
        }
    }

    fn weapon(form_key: &str) -> ItemDefinition {
        definition(
            form_key,
            InventoryCategory::Weapons,
            ItemDetails::Weapon(WeaponStats {
                damage: vec![DamageValue {
                    kind: DamageType::Physical,
                    amount: 10.0,
                }],
                fire_rate: 1.0,
                range: 1.0,
                accuracy: 1.0,
                ammo_name: None,
            }),
        )
    }

    fn apparel(form_key: &str, slot_mask: u64) -> ItemDefinition {
        definition(
            form_key,
            InventoryCategory::Apparel,
            ItemDetails::Apparel(ApparelStats {
                resistances: Vec::new(),
                covers: Vec::new(),
                slot_mask,
            }),
        )
    }

    fn world_with_items(items: Vec<ItemDefinition>) -> SimWorld {
        let mut sim = flat_world();
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items,
                ..PipBoyCatalog::default()
            }),
            crate::sim::pipboy::MarkerDiscoveryStart::All,
        );
        sim
    }

    fn equipped(sim: &SimWorld) -> Vec<String> {
        sim.pipboy_snapshot()
            .model
            .inventory
            .items
            .iter()
            .filter(|item| item.equipped)
            .filter_map(|item| item.form_key.clone())
            .collect()
    }

    fn keys(list: &[&str]) -> Vec<String> {
        list.iter().map(|key| (*key).to_owned()).collect()
    }

    #[test]
    fn form_keys_are_split_on_commas_and_trimmed() {
        assert_eq!(
            parse_dev_equip(" 004822:Fallout4.esm , 0A:T.esm").unwrap(),
            keys(&["004822:Fallout4.esm", "0A:T.esm"])
        );
        assert_eq!(parse_dev_equip("0A:T.esm").unwrap(), keys(&["0A:T.esm"]));
    }

    #[test]
    fn a_blank_value_or_an_empty_entry_is_rejected() {
        assert_eq!(parse_dev_equip("  "), Err(DevEquipError::Empty));
        for text in ["0A:T.esm,", ",0A:T.esm", "0A:T.esm, ,0B:T.esm"] {
            assert_eq!(
                parse_dev_equip(text),
                Err(DevEquipError::EmptyEntry(text.to_owned())),
                "{text}"
            );
        }
    }

    #[test]
    fn a_weapon_and_an_armor_are_added_and_equipped() {
        let mut sim = world_with_items(vec![weapon("W"), apparel("A", 8)]);

        sim.dev_equip(&keys(&["W", "A"])).unwrap();

        assert_eq!(equipped(&sim), ["W", "A"]);
    }

    #[test]
    fn a_later_weapon_displaces_an_earlier_one() {
        let mut sim = world_with_items(vec![weapon("W1"), weapon("W2")]);

        sim.dev_equip(&keys(&["W1", "W2"])).unwrap();

        assert_eq!(equipped(&sim), ["W2"]);
    }

    #[test]
    fn an_unknown_item_stops_the_list_and_is_named() {
        let mut sim = world_with_items(vec![weapon("W")]);

        let error = sim.dev_equip(&keys(&["W", "NOPE"])).unwrap_err();

        assert_eq!(
            error,
            DevEquipError::UnknownItem {
                form_key: "NOPE".to_owned()
            }
        );
        assert_eq!(equipped(&sim), ["W"], "what came before stays");
    }

    #[test]
    fn an_item_that_cannot_be_equipped_is_reported() {
        let mut sim = world_with_items(vec![definition(
            "M",
            InventoryCategory::Misc,
            ItemDetails::Misc,
        )]);

        let error = sim.dev_equip(&keys(&["M"])).unwrap_err();

        assert!(
            matches!(&error, DevEquipError::Equip { form_key, .. } if form_key == "M"),
            "{error}"
        );
    }
}
