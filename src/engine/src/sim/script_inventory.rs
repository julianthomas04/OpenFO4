//! What the scripts' inventory natives do to the player's inventory, by form key.
//!
//! The entries work on the same inventory the Pip-Boy shows and the first-person body is dressed
//! from, so a worn item that a script changes is seen by the body in the same frame. Equipping goes
//! through [`PipBoyModel::apply`], which keeps no UI bookkeeping: a refused script equip leaves the
//! Pip-Boy's last rejection alone and shows no message.
//!
//! Not built, for want of a source for the original's behaviour: `RemoveAllItems` (what it does
//! with worn items and caps), equipping an item the player does not hold (refused, not added), and
//! the inventory event and the `ADD_ITEM_TO_PLAYER` story event that a pickup raises (a script add
//! raises neither).

use super::inventory::{InventoryError, ItemId, RemoveError};
use super::pipboy::{CAPS_FORM_KEY, PipBoyAction, PipBoyActionError};
use super::{ItemGrantError, SimWorld};
use crate::utils::debug_once;

const EVENT_NOT_RAISED: &str = "event not raised: pending source";
const EVENT_NOT_RAISED_KEY: &str = "sim: script add event";

/// Why a script's inventory call changed nothing.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ScriptInventoryError {
    #[error("{form} has no catalog entry")]
    UnknownItem { form: String },
    #[error("the player holds no {form}")]
    NotHeld { form: String },
    #[error("the player holds {held} of {form}, {requested} were asked")]
    InsufficientUnits {
        form: String,
        requested: u32,
        held: u32,
    },
    #[error("{form} cannot be equipped")]
    NotEquippable { form: String },
    #[error("{form} is not equipped")]
    NotEquipped { form: String },
    #[error("no units were asked")]
    InvalidCount,
    #[error("{form} would exceed the largest stack")]
    CountOverflow { form: String },
    #[error("caps cannot be removed by a script yet")]
    CapsUnsupported,
    #[error("{form} is not held, and equipping an item that is not held is pending a source")]
    EquipNotHeldPendingSource { form: String },
    #[error(transparent)]
    Pipboy(PipBoyActionError),
}

fn from_grant_error(error: ItemGrantError) -> ScriptInventoryError {
    match error {
        ItemGrantError::UnknownItem { form_key } => {
            ScriptInventoryError::UnknownItem { form: form_key }
        }
        ItemGrantError::Inventory(InventoryError::ZeroUnits { .. }) => {
            ScriptInventoryError::InvalidCount
        }
        ItemGrantError::Inventory(InventoryError::CountOverflow { form_key, .. }) => {
            ScriptInventoryError::CountOverflow { form: form_key }
        }
        ItemGrantError::CapsOverflow { .. } => ScriptInventoryError::CountOverflow {
            form: CAPS_FORM_KEY.to_owned(),
        },
    }
}

fn from_remove_error(error: RemoveError, form_key: &str) -> ScriptInventoryError {
    let form = form_key.to_owned();
    match error {
        RemoveError::MissingStack(_) => ScriptInventoryError::NotHeld { form },
        RemoveError::InsufficientUnits {
            requested,
            available,
            ..
        } => ScriptInventoryError::InsufficientUnits {
            form,
            requested,
            held: available,
        },
    }
}

fn from_model_error(error: PipBoyActionError, form_key: &str) -> ScriptInventoryError {
    let form = form_key.to_owned();
    match error {
        PipBoyActionError::UnknownItem(_) => ScriptInventoryError::NotHeld { form },
        PipBoyActionError::NotEquippable(_) => ScriptInventoryError::NotEquippable { form },
        PipBoyActionError::NotEquipped(_) => ScriptInventoryError::NotEquipped { form },
        other => ScriptInventoryError::Pipboy(other),
    }
}

impl SimWorld {
    /// Adds `count` units of `form_key` to the player. Raises no inventory event.
    pub fn script_add_item(
        &mut self,
        form_key: &str,
        count: u32,
    ) -> Result<(), ScriptInventoryError> {
        if count == 0 {
            return Err(ScriptInventoryError::InvalidCount);
        }
        self.grant_units(form_key, count)
            .map_err(from_grant_error)?;
        debug_once(EVENT_NOT_RAISED_KEY, || EVENT_NOT_RAISED.to_owned());
        Ok(())
    }

    /// Takes `count` units of `form_key` from the player's stacks, lowest stack id first.
    pub fn script_remove_item(
        &mut self,
        form_key: &str,
        count: u32,
    ) -> Result<(), ScriptInventoryError> {
        if count == 0 {
            return Err(ScriptInventoryError::InvalidCount);
        }
        if form_key == CAPS_FORM_KEY {
            return Err(ScriptInventoryError::CapsUnsupported);
        }
        let stacks = self.stacks_of(form_key);
        if stacks.is_empty() {
            return Err(ScriptInventoryError::NotHeld {
                form: form_key.to_owned(),
            });
        }
        let held: u32 = stacks.iter().map(|(_, units)| units).sum();
        if held < count {
            return Err(ScriptInventoryError::InsufficientUnits {
                form: form_key.to_owned(),
                requested: count,
                held,
            });
        }
        let mut left = count;
        for (id, units) in stacks {
            if left == 0 {
                break;
            }
            let taken = units.min(left);
            self.pipboy
                .inventory
                .remove_units(id, taken)
                .map_err(|error| from_remove_error(error, form_key))?;
            left -= taken;
        }
        Ok(())
    }

    /// Equips the first held stack of `form_key`; an item that is not held is refused.
    pub fn script_equip_item(&mut self, form_key: &str) -> Result<(), ScriptInventoryError> {
        let Some(&(id, _)) = self.stacks_of(form_key).first() else {
            return Err(ScriptInventoryError::EquipNotHeldPendingSource {
                form: form_key.to_owned(),
            });
        };
        self.pipboy
            .apply(PipBoyAction::Equip(id))
            .map(drop)
            .map_err(|error| from_model_error(error, form_key))
    }

    /// Unequips the first worn stack of `form_key`.
    pub fn script_unequip_item(&mut self, form_key: &str) -> Result<(), ScriptInventoryError> {
        let stacks = self.stacks_of(form_key);
        let worn = stacks.iter().find(|(id, _)| {
            self.pipboy
                .inventory
                .item(*id)
                .is_some_and(|item| item.equipped)
        });
        let Some(&(id, _)) = worn.or(stacks.first()) else {
            return Err(ScriptInventoryError::NotHeld {
                form: form_key.to_owned(),
            });
        };
        self.pipboy
            .apply(PipBoyAction::Unequip(id))
            .map(drop)
            .map_err(|error| from_model_error(error, form_key))
    }

    /// The player's stacks of `form_key` with their units, lowest id first.
    fn stacks_of(&self, form_key: &str) -> Vec<(ItemId, u32)> {
        let mut stacks: Vec<_> = self
            .pipboy
            .inventory
            .items
            .iter()
            .filter(|item| item.form_key.as_deref() == Some(form_key))
            .map(|item| (item.id, item.count))
            .collect();
        stacks.sort_by_key(|(id, _)| *id);
        stacks
    }
}
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::audio::test_support::SharedBuffer;
    use crate::sim::inventory::{
        ApparelStats, DamageType, DamageValue, InventoryCategory, ItemDefinition, ItemDetails,
        ItemKind, WeaponStats,
    };
    use crate::sim::pipboy::test_support::{definition, item};
    use crate::sim::pipboy::{CAPS_FORM_KEY, MarkerDiscoveryStart, PipBoyCatalog};
    use crate::sim::test_world::flat_world;

    fn apparel(form_key: &str, slot_mask: u64) -> ItemDefinition {
        ItemDefinition {
            kind: ItemKind::Armor,
            category: InventoryCategory::Apparel,
            details: ItemDetails::Apparel(ApparelStats {
                resistances: Vec::new(),
                covers: Vec::new(),
                slot_mask,
            }),
            ..definition(form_key, form_key)
        }
    }

    fn weapon(form_key: &str) -> ItemDefinition {
        ItemDefinition {
            kind: ItemKind::Weapon,
            category: InventoryCategory::Weapons,
            details: ItemDetails::Weapon(WeaponStats {
                damage: vec![DamageValue {
                    kind: DamageType::Physical,
                    amount: 10.0,
                }],
                fire_rate: 1.0,
                range: 1.0,
                accuracy: 1.0,
                ammo_name: None,
            }),
            ..definition(form_key, form_key)
        }
    }

    fn misc(form_key: &str) -> ItemDefinition {
        definition(form_key, form_key)
    }

    fn world(items: Vec<ItemDefinition>) -> SimWorld {
        let mut sim = flat_world();
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items,
                ..PipBoyCatalog::default()
            }),
            MarkerDiscoveryStart::All,
        );
        sim
    }

    fn held(sim: &SimWorld, form_key: &str) -> u32 {
        sim.pipboy
            .inventory
            .items
            .iter()
            .filter(|item| item.form_key.as_deref() == Some(form_key))
            .map(|item| item.count)
            .sum()
    }

    fn worn(sim: &SimWorld) -> Vec<String> {
        sim.pipboy
            .inventory
            .items
            .iter()
            .filter(|item| item.equipped)
            .filter_map(|item| item.form_key.clone())
            .collect()
    }

    fn form(key: &str) -> String {
        key.to_owned()
    }

    #[test]
    fn adding_creates_an_unworn_stack_and_a_second_add_grows_it_and_keeps_it_worn() {
        let mut sim = world(vec![apparel("A", 8)]);

        sim.script_add_item("A", 2).unwrap();

        assert_eq!(held(&sim, "A"), 2);
        assert_eq!(worn(&sim), Vec::<String>::new());
        sim.script_equip_item("A").unwrap();
        sim.script_add_item("A", 3).unwrap();
        assert_eq!(held(&sim, "A"), 5);
        assert_eq!(worn(&sim), ["A"]);
    }

    #[test]
    fn adding_an_unknown_item_or_no_units_is_refused_and_changes_nothing() {
        let mut sim = world(vec![misc("M")]);

        assert_eq!(
            sim.script_add_item("NOPE", 1),
            Err(ScriptInventoryError::UnknownItem { form: form("NOPE") })
        );
        assert_eq!(
            sim.script_add_item("M", 0),
            Err(ScriptInventoryError::InvalidCount)
        );
        assert_eq!(sim.pipboy.inventory.items.len(), 0);
    }

    #[test]
    fn a_script_add_raises_no_inventory_event_and_says_so_once_at_debug() {
        let mut sim = world(vec![misc("M")]);
        let log = SharedBuffer::default();
        let _capture = log.capture("debug");

        sim.script_add_item("M", 1).unwrap();
        sim.script_add_item("M", 1).unwrap();

        assert_eq!(held(&sim, "M"), 2);
        assert_eq!(sim.drain_inventory_events().len(), 0);
        let said = log
            .drain()
            .lines()
            .filter(|line| line.contains(EVENT_NOT_RAISED))
            .count();
        assert_eq!(said, 1);
    }

    #[test]
    fn equipping_wears_the_item_and_a_second_piece_of_the_slot_displaces_the_first() {
        let mut sim = world(vec![apparel("A", 8), apparel("B", 8)]);
        sim.script_add_item("A", 1).unwrap();
        sim.script_add_item("B", 1).unwrap();

        sim.script_equip_item("A").unwrap();
        assert_eq!(worn(&sim), ["A"]);
        sim.script_equip_item("B").unwrap();

        assert_eq!(worn(&sim), ["B"]);
    }

    #[test]
    fn a_refused_script_equip_leaves_the_pipboys_rejection_state_alone() {
        let mut sim = world(vec![misc("M")]);
        sim.script_add_item("M", 1).unwrap();

        let result = sim.script_equip_item("M");

        assert_eq!(
            result,
            Err(ScriptInventoryError::NotEquippable { form: form("M") })
        );
        assert_eq!(sim.pipboy.last_rejection, None);
        assert_eq!(sim.pipboy.rejection_count, 0);
    }

    #[test]
    fn a_successful_script_equip_keeps_a_rejection_the_pipboy_already_holds() {
        let mut sim = world(vec![apparel("A", 8)]);
        sim.script_add_item("A", 1).unwrap();
        sim.pipboy.last_rejection = Some(PipBoyActionError::ZeroQuantity);
        sim.pipboy.rejection_count = 3;

        sim.script_equip_item("A").unwrap();

        assert_eq!(worn(&sim), ["A"]);
        assert_eq!(
            sim.pipboy.last_rejection,
            Some(PipBoyActionError::ZeroQuantity)
        );
        assert_eq!(sim.pipboy.rejection_count, 3);
    }

    #[test]
    fn unequipping_takes_the_item_off_and_an_unworn_item_is_refused() {
        let mut sim = world(vec![apparel("A", 8)]);
        sim.script_add_item("A", 1).unwrap();
        sim.script_equip_item("A").unwrap();
        assert_eq!(worn(&sim), ["A"]);

        sim.script_unequip_item("A").unwrap();

        assert_eq!(worn(&sim), Vec::<String>::new());
        assert_eq!(
            sim.script_unequip_item("A"),
            Err(ScriptInventoryError::NotEquipped { form: form("A") })
        );
    }

    #[test]
    fn a_script_unequip_leaves_the_pipboys_rejection_state_alone() {
        let mut sim = world(vec![apparel("A", 8)]);
        sim.script_add_item("A", 1).unwrap();
        sim.script_equip_item("A").unwrap();
        sim.pipboy.last_rejection = Some(PipBoyActionError::ZeroQuantity);
        sim.pipboy.rejection_count = 3;

        sim.script_unequip_item("A").unwrap();
        assert_eq!(worn(&sim), Vec::<String>::new());
        let refused = sim.script_unequip_item("A");

        assert_eq!(
            refused,
            Err(ScriptInventoryError::NotEquipped { form: form("A") })
        );
        assert_eq!(
            sim.pipboy.last_rejection,
            Some(PipBoyActionError::ZeroQuantity)
        );
        assert_eq!(sim.pipboy.rejection_count, 3);
    }

    #[test]
    fn removing_the_last_unit_of_a_worn_stack_drops_it_and_removing_some_keeps_it_worn() {
        let mut sim = world(vec![apparel("A", 8)]);
        sim.script_add_item("A", 2).unwrap();
        sim.script_equip_item("A").unwrap();
        assert_eq!(held(&sim, "A"), 2);

        sim.script_remove_item("A", 1).unwrap();
        assert_eq!((held(&sim, "A"), worn(&sim)), (1, vec![form("A")]));
        sim.script_remove_item("A", 1).unwrap();

        assert_eq!((held(&sim, "A"), worn(&sim)), (0, Vec::new()));
        assert_eq!(sim.pipboy.inventory.items.len(), 0);
    }

    #[test]
    fn removing_the_equipped_weapon_leaves_nothing_in_hand() {
        let mut sim = world(vec![weapon("W")]);
        sim.script_add_item("W", 1).unwrap();
        sim.script_equip_item("W").unwrap();
        assert!(sim.pipboy.inventory.equipped_weapon().is_some());

        sim.script_remove_item("W", 1).unwrap();

        assert!(sim.pipboy.inventory.equipped_weapon().is_none());
    }

    #[test]
    fn a_removal_is_checked_for_units_caps_stack_and_amount_in_that_order() {
        let mut sim = world(vec![misc("M")]);

        assert_eq!(
            sim.script_remove_item("M", 0),
            Err(ScriptInventoryError::InvalidCount)
        );
        assert_eq!(
            sim.script_remove_item(CAPS_FORM_KEY, 1),
            Err(ScriptInventoryError::CapsUnsupported)
        );
        assert_eq!(
            sim.script_remove_item("M", 1),
            Err(ScriptInventoryError::NotHeld { form: form("M") })
        );
        sim.script_add_item("M", 2).unwrap();
        assert_eq!(held(&sim, "M"), 2);
        assert_eq!(
            sim.script_remove_item("M", 3),
            Err(ScriptInventoryError::InsufficientUnits {
                form: form("M"),
                requested: 3,
                held: 2
            })
        );
        assert_eq!(held(&sim, "M"), 2);
    }

    #[test]
    fn a_removal_across_two_stacks_of_one_form_takes_the_lower_id_first() {
        let mut sim = world(vec![misc("M")]);
        let mut plain = item("M", InventoryCategory::Misc, ItemDetails::Misc);
        plain.form_key = Some(form("M"));
        plain.count = 2;
        let mut other = item("M", InventoryCategory::Misc, ItemDetails::Aid(Vec::new()));
        other.form_key = Some(form("M"));
        other.count = 2;
        let first = sim.pipboy.inventory.insert(plain);
        let second = sim.pipboy.inventory.insert(other);
        assert_eq!(held(&sim, "M"), 4);

        sim.script_remove_item("M", 3).unwrap();

        let left: Vec<_> = sim
            .pipboy
            .inventory
            .items
            .iter()
            .map(|item| (item.id, item.count))
            .collect();
        assert_eq!(left, [(second, 1)]);
        assert_ne!(first, second);
    }

    #[test]
    fn caps_move_with_an_add_and_are_neither_removable_nor_equippable() {
        let mut sim = world(Vec::new());

        sim.script_add_item(CAPS_FORM_KEY, 50).unwrap();

        assert_eq!(sim.pipboy.caps, 50);
        assert_eq!(
            sim.script_remove_item(CAPS_FORM_KEY, 1),
            Err(ScriptInventoryError::CapsUnsupported)
        );
        assert_eq!(
            sim.script_equip_item(CAPS_FORM_KEY),
            Err(ScriptInventoryError::EquipNotHeldPendingSource {
                form: form(CAPS_FORM_KEY)
            })
        );
        assert_eq!(
            sim.script_unequip_item(CAPS_FORM_KEY),
            Err(ScriptInventoryError::NotHeld {
                form: form(CAPS_FORM_KEY)
            })
        );
        assert_eq!(sim.pipboy.caps, 50);
    }

    #[test]
    fn equipping_an_item_that_is_not_held_is_refused_as_pending_a_source_and_adds_nothing() {
        let mut sim = world(vec![apparel("A", 8)]);

        let result = sim.script_equip_item("A");

        assert_eq!(
            result,
            Err(ScriptInventoryError::EquipNotHeldPendingSource { form: form("A") })
        );
        assert_eq!(sim.pipboy.inventory.items.len(), 0);
        assert_eq!(sim.pipboy.last_rejection, None);
    }

    #[test]
    fn unequipping_an_item_that_is_not_held_is_not_held() {
        let mut sim = world(vec![apparel("A", 8)]);

        assert_eq!(
            sim.script_unequip_item("A"),
            Err(ScriptInventoryError::NotHeld { form: form("A") })
        );
    }

    #[test]
    fn a_grant_error_becomes_the_script_error_of_the_same_cause() {
        assert_eq!(
            from_grant_error(ItemGrantError::UnknownItem {
                form_key: form("F")
            }),
            ScriptInventoryError::UnknownItem { form: form("F") }
        );
        assert_eq!(
            from_grant_error(ItemGrantError::Inventory(InventoryError::ZeroUnits {
                form_key: form("F")
            })),
            ScriptInventoryError::InvalidCount
        );
        assert_eq!(
            from_grant_error(ItemGrantError::Inventory(InventoryError::CountOverflow {
                form_key: form("F"),
                max: u32::MAX
            })),
            ScriptInventoryError::CountOverflow { form: form("F") }
        );
        assert_eq!(
            from_grant_error(ItemGrantError::CapsOverflow { held: 1, count: 2 }),
            ScriptInventoryError::CountOverflow {
                form: form(CAPS_FORM_KEY)
            }
        );
    }

    #[test]
    fn a_remove_error_becomes_the_script_error_of_the_same_cause() {
        assert_eq!(
            from_remove_error(RemoveError::MissingStack(ItemId(4)), "F"),
            ScriptInventoryError::NotHeld { form: form("F") }
        );
        assert_eq!(
            from_remove_error(
                RemoveError::InsufficientUnits {
                    id: ItemId(4),
                    requested: 3,
                    available: 2
                },
                "F"
            ),
            ScriptInventoryError::InsufficientUnits {
                form: form("F"),
                requested: 3,
                held: 2
            }
        );
    }

    #[test]
    fn a_model_error_becomes_the_script_error_of_the_same_cause_and_any_other_is_carried() {
        assert_eq!(
            from_model_error(PipBoyActionError::UnknownItem(ItemId(0)), "F"),
            ScriptInventoryError::NotHeld { form: form("F") }
        );
        assert_eq!(
            from_model_error(PipBoyActionError::NotEquippable(ItemId(0)), "F"),
            ScriptInventoryError::NotEquippable { form: form("F") }
        );
        assert_eq!(
            from_model_error(PipBoyActionError::NotEquipped(ItemId(0)), "F"),
            ScriptInventoryError::NotEquipped { form: form("F") }
        );
        assert_eq!(
            from_model_error(PipBoyActionError::ZeroQuantity, "F"),
            ScriptInventoryError::Pipboy(PipBoyActionError::ZeroQuantity)
        );
    }
}
