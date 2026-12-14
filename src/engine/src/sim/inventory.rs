//! Item stacks and the plain store that holds them, shared by the player and by containers.

use super::limb::Limb;

/// Handle of one stack, unique within its inventory for the session: [`Inventory::insert`] hands
/// it out and never reuses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u32);

/// The record type an item definition comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Weapon,
    Armor,
    Aid,
    Ammo,
    Misc,
    Book,
    Holotape,
    Key,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemDefinition {
    pub form_key: String,
    pub kind: ItemKind,
    pub editor_id: Option<String>,
    pub name: String,
    pub category: InventoryCategory,
    pub weight: f32,
    pub value: u32,
    pub details: ItemDetails,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InventoryCategory {
    Weapons,
    Apparel,
    Aid,
    Misc,
    Junk,
    Mods,
    Ammo,
}

impl InventoryCategory {
    pub const ALL: [InventoryCategory; 7] = [
        InventoryCategory::Weapons,
        InventoryCategory::Apparel,
        InventoryCategory::Aid,
        InventoryCategory::Misc,
        InventoryCategory::Junk,
        InventoryCategory::Mods,
        InventoryCategory::Ammo,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DamageType {
    Physical,
    Energy,
    Radiation,
    Poison,
    Cryo,
    Fire,
}

impl DamageType {
    pub const ALL: [DamageType; 6] = [
        DamageType::Physical,
        DamageType::Energy,
        DamageType::Radiation,
        DamageType::Poison,
        DamageType::Cryo,
        DamageType::Fire,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DamageValue {
    pub kind: DamageType,
    pub amount: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WeaponStats {
    pub damage: Vec<DamageValue>,
    pub fire_rate: f32,
    pub range: f32,
    pub accuracy: f32,
    /// Display name of the ammunition the weapon fires; `None` for melee and unarmed.
    pub ammo_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApparelStats {
    pub resistances: Vec<DamageValue>,
    /// Limbs the piece covers; drives the paper doll.
    pub covers: Vec<Limb>,
    /// Biped slot bit mask; two equipped pieces never share a bit.
    pub slot_mask: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AidEffect {
    pub description: String,
    /// Health restored on use, in hit points; `0` for effects that do not heal.
    pub restores_hp: f32,
    pub duration_seconds: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentAmount {
    pub component: String,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ItemDetails {
    Weapon(WeaponStats),
    Apparel(ApparelStats),
    Aid(Vec<AidEffect>),
    Misc,
    Junk(Vec<ComponentAmount>),
    Mod,
    Ammo,
}

/// Number of favourites-wheel slots.
pub const FAVOURITE_SLOT_COUNT: u8 = 12;

/// One of the twelve favourites-wheel slots, `0..12`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FavouriteSlot(pub u8);

#[derive(Clone, Debug, PartialEq)]
pub struct InventoryItem {
    pub id: ItemId,
    /// Source record (`"00000A:Fallout4.esm"`); `None` for items with no record.
    pub form_key: Option<String>,
    pub name: String,
    pub category: InventoryCategory,
    pub count: u32,
    /// Weight of one unit.
    pub weight: f32,
    /// Value in caps of one unit.
    pub value: u32,
    pub equipped: bool,
    pub favourite: Option<FavouriteSlot>,
    pub legendary: bool,
    pub details: ItemDetails,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SortMode {
    #[default]
    Alphabetical,
    Damage,
    RateOfFire,
    Range,
    Accuracy,
    Value,
    Weight,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inventory {
    pub items: Vec<InventoryItem>,
    /// The next id [`Inventory::insert`] hands out; ids are never reused after a stack goes away.
    pub(crate) next_item_id: u32,
}

/// The sort modes every list but the weapons' offers, in cycling order.
const COMMON_SORT_MODES: [SortMode; 3] =
    [SortMode::Alphabetical, SortMode::Value, SortMode::Weight];

impl InventoryCategory {
    /// The sort modes the category's list offers, in cycling order; the first is the default.
    pub fn sort_modes(self) -> &'static [SortMode] {
        match self {
            InventoryCategory::Weapons => &SortMode::ALL,
            _ => &COMMON_SORT_MODES,
        }
    }
}

impl SortMode {
    /// Every mode, in the order of the Pip-Boy's sort labels (`Pipboy_InvPage.<init>#SortText=`
    /// indices 0 to 6).
    pub const ALL: [SortMode; 7] = [
        SortMode::Alphabetical,
        SortMode::Damage,
        SortMode::RateOfFire,
        SortMode::Range,
        SortMode::Accuracy,
        SortMode::Value,
        SortMode::Weight,
    ];

    pub fn is_valid_for(self, category: InventoryCategory) -> bool {
        category.sort_modes().contains(&self)
    }

    /// The mode after this one in the cycle `modes`; the first when this one is not in it.
    #[must_use]
    pub fn next_in(self, modes: &[SortMode]) -> SortMode {
        let index = modes
            .iter()
            .position(|mode| *mode == self)
            .map_or(0, |i| (i + 1) % modes.len());
        modes[index]
    }
}

impl InventoryItem {
    fn weapon_stats(&self) -> Option<&WeaponStats> {
        match &self.details {
            ItemDetails::Weapon(stats) => Some(stats),
            _ => None,
        }
    }

    /// Sum of every damage component; `0` for anything that is not a weapon.
    pub fn total_damage(&self) -> f32 {
        self.weapon_stats()
            .map_or(0.0, |stats| stats.damage.iter().map(|d| d.amount).sum())
    }

    /// What a damage sort ranks by: a weapon's total damage, a piece of apparel's total damage
    /// resistance, nothing for anything else. The apparel's part is measured in the original only
    /// as far as a piece of resistance 35 sorting above weapons of less damage in the transfer
    /// screen's mixed list (job 20261214-1809-cl_xfer_click, part `cl_xfer_nav`, frame
    /// `nav_z_cab_1`). Assumption, unmeasured: its resistances add up, as a weapon's damage types
    /// do.
    fn damage_or_resistance(&self) -> f32 {
        match &self.details {
            ItemDetails::Apparel(stats) => stats.resistances.iter().map(|r| r.amount).sum(),
            _ => self.total_damage(),
        }
    }

    fn sort_metric(&self, mode: SortMode) -> f32 {
        match mode {
            SortMode::Alphabetical => 0.0,
            SortMode::Damage => self.damage_or_resistance(),
            SortMode::RateOfFire => self.weapon_stats().map_or(0.0, |s| s.fire_rate),
            SortMode::Range => self.weapon_stats().map_or(0.0, |s| s.range),
            SortMode::Accuracy => self.weapon_stats().map_or(0.0, |s| s.accuracy),
            SortMode::Value => self.value as f32,
            SortMode::Weight => self.weight,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InventoryError {
    #[error("cannot add zero units of {form_key}")]
    ZeroUnits { form_key: String },
    #[error("the stack of {form_key} would exceed {max} units")]
    CountOverflow { form_key: String, max: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RemoveError {
    #[error("no stack {0:?}")]
    MissingStack(ItemId),
    #[error("cannot remove {requested} units of {id:?}, it holds {available}")]
    InsufficientUnits {
        id: ItemId,
        requested: u32,
        available: u32,
    },
}

/// Adds `count` units to `stack`, the stack of `form_key` they join.
fn grow(stack: &mut InventoryItem, count: u32, form_key: &str) -> Result<ItemId, InventoryError> {
    stack.count = stack
        .count
        .checked_add(count)
        .ok_or_else(|| InventoryError::CountOverflow {
            form_key: form_key.to_owned(),
            max: u32::MAX,
        })?;
    Ok(stack.id)
}

impl Inventory {
    /// The items of `category` in the order `mode` gives the list.
    /// Alphabetical ascending; every other mode descending by its metric, ties by name.
    pub fn listed(&self, category: InventoryCategory, mode: SortMode) -> Vec<&InventoryItem> {
        self.listed_where(|shown| shown == category, mode)
    }

    /// The items of every category `shows` takes, in the order [`Self::listed`] gives.
    pub fn listed_where(
        &self,
        shows: impl Fn(InventoryCategory) -> bool,
        mode: SortMode,
    ) -> Vec<&InventoryItem> {
        let mut listed: Vec<&InventoryItem> = self
            .items
            .iter()
            .filter(|item| shows(item.category))
            .collect();
        listed.sort_by_cached_key(|item| (item.name.to_lowercase(), item.id));
        if mode != SortMode::Alphabetical {
            listed.sort_by(|a, b| b.sort_metric(mode).total_cmp(&a.sort_metric(mode)));
        }
        listed
    }

    /// The weapon in the player's hand: the first equipped weapon stack. The one place that
    /// decides, for the animation and for the weapon model alike.
    pub fn equipped_weapon(&self) -> Option<&InventoryItem> {
        self.items
            .iter()
            .find(|item| item.equipped && item.weapon_stats().is_some())
    }

    /// Total weight carried, every stack counted.
    pub fn carried_weight(&self) -> f32 {
        self.items
            .iter()
            .map(|item| item.weight * item.count as f32)
            .sum()
    }

    /// Adds `item` as a new stack under a fresh id (`item.id` is ignored) and returns that id.
    pub fn insert(&mut self, mut item: InventoryItem) -> ItemId {
        let first_unused = self.items.iter().map(|i| i.id.0 + 1).max().unwrap_or(0);
        let id = ItemId(self.next_item_id.max(first_unused));
        self.next_item_id = id.0 + 1;
        item.id = id;
        self.items.push(item);
        id
    }

    /// Adds `count` units of `definition`: into the first stack that [joins](Self::joining) them
    /// (leaving that stack's `equipped`, `favourite` and `legendary` as they are), else as a new
    /// stack. Returns the stack's id; the inventory is unchanged on `Err`.
    pub fn add_units(
        &mut self,
        definition: &ItemDefinition,
        count: u32,
    ) -> Result<ItemId, InventoryError> {
        if count == 0 {
            return Err(InventoryError::ZeroUnits {
                form_key: definition.form_key.clone(),
            });
        }
        if let Some(stack) = self.joining(&definition.form_key, &definition.details, false) {
            return grow(stack, count, &definition.form_key);
        }
        Ok(self.insert(InventoryItem {
            id: ItemId(0),
            form_key: Some(definition.form_key.clone()),
            name: definition.name.clone(),
            category: definition.category,
            count,
            weight: definition.weight,
            value: definition.value,
            equipped: false,
            favourite: None,
            legendary: false,
            details: definition.details.clone(),
        }))
    }

    /// Adds `count` units moved out of `stack`, another inventory's stack, keeping its own data:
    /// they join a stack as [`Self::add_units`] adds units, so a stack with other details or a
    /// legendary one stays a stack of its own, and a new stack carries the moved stack's name,
    /// category, weight, value, details and legendary flag. Being equipped and holding a favourite
    /// slot belong to the inventory a stack is in, so the units arrive unequipped and without a
    /// slot. Returns the stack's id; the inventory is unchanged on `Err`.
    pub fn add_moved(
        &mut self,
        stack: &InventoryItem,
        count: u32,
    ) -> Result<ItemId, InventoryError> {
        let form_key = stack.form_key.clone().unwrap_or_else(|| stack.name.clone());
        if count == 0 {
            return Err(InventoryError::ZeroUnits { form_key });
        }
        if let Some(record) = stack.form_key.as_deref()
            && let Some(joined) = self.joining(record, &stack.details, stack.legendary)
        {
            return grow(joined, count, &form_key);
        }
        Ok(self.insert(InventoryItem {
            count,
            equipped: false,
            favourite: None,
            ..stack.clone()
        }))
    }

    /// The stack that units of the record `form_key` with `details` join, whether picked up or
    /// moved in from another inventory: the first stack of that record with the same details,
    /// equipped or not, while neither it nor the units are legendary.
    fn joining(
        &mut self,
        form_key: &str,
        details: &ItemDetails,
        legendary: bool,
    ) -> Option<&mut InventoryItem> {
        if legendary {
            return None;
        }
        self.items.iter_mut().find(|item| {
            item.form_key.as_deref() == Some(form_key)
                && !item.legendary
                && item.details == *details
        })
    }

    /// Removes `count` units of a stack; an emptied stack goes away together with its equipped and
    /// favourite state. The inventory is unchanged on `Err`.
    pub fn remove_units(&mut self, id: ItemId, count: u32) -> Result<(), RemoveError> {
        let index = self
            .items
            .iter()
            .position(|item| item.id == id)
            .ok_or(RemoveError::MissingStack(id))?;
        let available = self.items[index].count;
        let remaining = available
            .checked_sub(count)
            .ok_or(RemoveError::InsufficientUnits {
                id,
                requested: count,
                available,
            })?;
        if remaining == 0 {
            self.items.remove(index);
        } else {
            self.items[index].count = remaining;
        }
        Ok(())
    }

    pub fn item(&self, id: ItemId) -> Option<&InventoryItem> {
        self.items.iter().find(|item| item.id == id)
    }

    pub(super) fn item_mut(&mut self, id: ItemId) -> Option<&mut InventoryItem> {
        self.items.iter_mut().find(|item| item.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::pipboy::test_support::{aid, apparel, definition, weapon};

    fn inventory_of(items: Vec<InventoryItem>) -> Inventory {
        let mut inventory = Inventory::default();
        for item in items {
            inventory.insert(item);
        }
        inventory
    }

    fn names(listed: &[&InventoryItem]) -> Vec<String> {
        listed.iter().map(|item| item.name.clone()).collect()
    }

    fn arsenal() -> Inventory {
        let mut heavy = weapon("Zeta Cannon", 90.0, 2.0);
        heavy.weight = 20.0;
        heavy.value = 500;
        let mut fast = weapon("alpha smg", 10.0, 90.0);
        fast.weight = 5.0;
        fast.value = 80;
        let mut balanced = weapon("Mid Rifle", 30.0, 20.0);
        balanced.weight = 8.0;
        balanced.value = 200;
        inventory_of(vec![heavy, fast, balanced, aid("Stimpak", 40.0, None)])
    }

    #[test]
    fn the_equipped_weapon_is_the_first_equipped_weapon_stack() {
        let mut spare = weapon("Spare", 1.0, 1.0);
        spare.equipped = false;
        let mut vest = aid("Vest", 1.0, None);
        vest.equipped = true;
        let mut first = weapon("First", 1.0, 1.0);
        first.equipped = true;
        let mut second = weapon("Second", 1.0, 1.0);
        second.equipped = true;
        let inventory = inventory_of(vec![spare, vest, first, second]);
        assert_eq!(
            inventory.equipped_weapon().map(|item| item.name.as_str()),
            Some("First")
        );
    }

    #[test]
    fn a_damage_sort_ranks_apparel_by_its_total_resistance_among_weapons() {
        let mut vest = apparel("Test Vest", 1);
        let ItemDetails::Apparel(stats) = &mut vest.details else {
            unreachable!("apparel has apparel details");
        };
        stats.resistances = vec![
            DamageValue {
                kind: DamageType::Physical,
                amount: 20.0,
            },
            DamageValue {
                kind: DamageType::Energy,
                amount: 15.0,
            },
        ];
        let inventory = inventory_of(vec![
            aid("Test Aid", 1.0, None),
            weapon("Test Rifle", 33.0, 1.0),
            vest,
        ]);

        assert_eq!(
            names(&inventory.listed_where(|_| true, SortMode::Damage)),
            ["Test Vest", "Test Rifle", "Test Aid"]
        );
    }

    #[test]
    fn without_an_equipped_weapon_stack_nothing_is_in_hand() {
        let mut vest = aid("Vest", 1.0, None);
        vest.equipped = true;
        let inventory = inventory_of(vec![weapon("Spare", 1.0, 1.0), vest]);
        assert_eq!(inventory.equipped_weapon(), None);
        assert_eq!(Inventory::default().equipped_weapon(), None);
    }

    #[test]
    fn listing_is_alphabetical_ignoring_case_by_default_and_per_category() {
        let inventory = arsenal();
        assert_eq!(
            names(&inventory.listed(InventoryCategory::Weapons, SortMode::Alphabetical)),
            ["alpha smg", "Mid Rifle", "Zeta Cannon"]
        );
        assert_eq!(
            names(&inventory.listed(InventoryCategory::Aid, SortMode::Alphabetical)),
            ["Stimpak"]
        );
        assert_eq!(
            inventory.listed(InventoryCategory::Ammo, SortMode::Alphabetical),
            [] as [&InventoryItem; 0]
        );
    }

    #[test]
    fn metric_modes_sort_descending() {
        let inventory = arsenal();
        let expectations = [
            (SortMode::Damage, ["Zeta Cannon", "Mid Rifle", "alpha smg"]),
            (
                SortMode::RateOfFire,
                ["alpha smg", "Mid Rifle", "Zeta Cannon"],
            ),
            (SortMode::Weight, ["Zeta Cannon", "Mid Rifle", "alpha smg"]),
            (SortMode::Value, ["Zeta Cannon", "Mid Rifle", "alpha smg"]),
        ];
        for (mode, expected) in expectations {
            assert_eq!(
                names(&inventory.listed(InventoryCategory::Weapons, mode)),
                expected,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn range_and_accuracy_modes_order_by_their_stat() {
        let mut short = weapon("Short", 1.0, 1.0);
        let mut long = weapon("Long", 1.0, 1.0);
        if let ItemDetails::Weapon(stats) = &mut short.details {
            stats.range = 10.0;
            stats.accuracy = 90.0;
        }
        if let ItemDetails::Weapon(stats) = &mut long.details {
            stats.range = 300.0;
            stats.accuracy = 20.0;
        }
        let inventory = inventory_of(vec![short, long]);
        assert_eq!(
            names(&inventory.listed(InventoryCategory::Weapons, SortMode::Range)),
            ["Long", "Short"]
        );
        assert_eq!(
            names(&inventory.listed(InventoryCategory::Weapons, SortMode::Accuracy)),
            ["Short", "Long"]
        );
    }

    #[test]
    fn equal_metrics_fall_back_to_alphabetical() {
        let inventory = inventory_of(vec![weapon("B", 5.0, 1.0), weapon("A", 5.0, 1.0)]);
        assert_eq!(
            names(&inventory.listed(InventoryCategory::Weapons, SortMode::Damage)),
            ["A", "B"]
        );
    }

    #[test]
    fn carried_weight_counts_every_unit_of_every_stack() {
        let mut stimpaks = aid("Stimpak", 40.0, None);
        stimpaks.count = 3;
        stimpaks.weight = 0.5;
        let mut rifle = weapon("Rifle", 1.0, 1.0);
        rifle.weight = 6.0;
        let inventory = inventory_of(vec![stimpaks, rifle]);
        assert!((inventory.carried_weight() - 7.5).abs() < f32::EPSILON);
        assert!(Inventory::default().carried_weight().abs() < f32::EPSILON);
    }

    #[test]
    fn insert_allocates_distinct_ids() {
        let mut inventory = Inventory::default();
        let first = inventory.insert(weapon("A", 1.0, 1.0));
        let second = inventory.insert(weapon("B", 1.0, 1.0));
        assert_ne!(first, second);
        assert_eq!(inventory.item(second).unwrap().name, "B");
    }

    #[test]
    fn an_id_is_not_reused_after_the_newest_stack_is_removed() {
        let mut inventory = Inventory::default();
        inventory.insert(weapon("A", 1.0, 1.0));
        let removed = inventory.insert(weapon("B", 1.0, 1.0));
        inventory.items.retain(|item| item.id != removed);
        let replacement = inventory.insert(weapon("C", 1.0, 1.0));
        assert_ne!(replacement, removed);
        assert!(inventory.item(removed).is_none());
    }

    #[test]
    fn insert_skips_ids_already_taken_by_stacks_placed_directly() {
        let mut inventory = Inventory::default();
        let mut placed = weapon("Placed", 1.0, 1.0);
        placed.id = ItemId(7);
        inventory.items.push(placed);
        assert_eq!(inventory.insert(weapon("New", 1.0, 1.0)), ItemId(8));
    }

    #[test]
    fn only_weapons_offer_the_weapon_stat_modes() {
        for category in InventoryCategory::ALL {
            let modes = category.sort_modes();
            assert_eq!(modes[0], SortMode::Alphabetical);
            assert!(modes.contains(&SortMode::Value) && modes.contains(&SortMode::Weight));
            assert_eq!(
                modes.contains(&SortMode::Damage),
                category == InventoryCategory::Weapons,
                "{category:?}"
            );
        }
        assert!(SortMode::Range.is_valid_for(InventoryCategory::Weapons));
        assert!(!SortMode::Range.is_valid_for(InventoryCategory::Aid));
    }

    const GIZMO: &str = "0AA001:Test.esm";

    fn stacks_of(inventory: &Inventory, form_key: &str) -> Vec<(u32, bool)> {
        inventory
            .items
            .iter()
            .filter(|item| item.form_key.as_deref() == Some(form_key))
            .map(|item| (item.count, item.legendary))
            .collect()
    }

    #[test]
    fn adding_a_new_item_creates_a_fresh_unequipped_stack_from_the_definition() {
        let mut inventory = Inventory::default();
        let mut gizmo = definition(GIZMO, "Flux Gizmo");
        gizmo.category = InventoryCategory::Junk;
        gizmo.details = ItemDetails::Junk(vec![ComponentAmount {
            component: "Steel".to_owned(),
            count: 3,
        }]);

        let id = inventory.add_units(&gizmo, 4).unwrap();

        let stack = inventory.item(id).unwrap();
        assert_eq!(stack.form_key.as_deref(), Some(GIZMO));
        assert_eq!(stack.name, "Flux Gizmo");
        assert_eq!(stack.category, InventoryCategory::Junk);
        assert_eq!(stack.count, 4);
        assert!((stack.weight - 2.0).abs() < f32::EPSILON && stack.value == 7);
        assert!(!stack.equipped && stack.favourite.is_none() && !stack.legendary);
        assert_eq!(stack.details, gizmo.details);
        assert_eq!(inventory.items.len(), 1);
    }

    #[test]
    fn adding_units_of_a_held_item_grows_its_stack_and_keeps_equipped_and_favourite() {
        let mut inventory = Inventory::default();
        let gizmo = definition(GIZMO, "Flux Gizmo");
        let id = inventory.add_units(&gizmo, 2).unwrap();
        let stack = inventory.item_mut(id).unwrap();
        stack.equipped = true;
        stack.favourite = Some(FavouriteSlot(5));

        let merged = inventory.add_units(&gizmo, 3).unwrap();

        assert_eq!(merged, id);
        let stack = inventory.item(id).unwrap();
        assert_eq!(stack.count, 5);
        assert!(stack.equipped);
        assert_eq!(stack.favourite, Some(FavouriteSlot(5)));
        assert_eq!(inventory.items.len(), 1);
    }

    #[test]
    fn a_legendary_stack_never_absorbs_units_but_a_plain_one_beside_it_does() {
        let mut inventory = Inventory::default();
        let gizmo = definition(GIZMO, "Flux Gizmo");
        let legendary = inventory.add_units(&gizmo, 1).unwrap();
        inventory.item_mut(legendary).unwrap().legendary = true;

        let plain = inventory.add_units(&gizmo, 2).unwrap();
        assert_ne!(plain, legendary);
        let again = inventory.add_units(&gizmo, 5).unwrap();

        assert_eq!(again, plain);
        assert_eq!(stacks_of(&inventory, GIZMO), [(1, true), (7, false)]);
    }

    #[test]
    fn merging_picks_the_first_plain_stack_of_the_same_record_only() {
        let mut inventory = Inventory::default();
        let other = inventory
            .add_units(&definition("0AA002:Test.esm", "Quill Sprocket"), 9)
            .unwrap();
        let first = inventory
            .add_units(&definition(GIZMO, "Flux Gizmo"), 1)
            .unwrap();
        let mut duplicate = weapon("Flux Gizmo", 1.0, 1.0);
        duplicate.form_key = Some(GIZMO.to_owned());
        inventory.insert(duplicate);

        let merged = inventory
            .add_units(&definition(GIZMO, "Flux Gizmo"), 1)
            .unwrap();

        assert_eq!(merged, first);
        assert_eq!(inventory.item(other).unwrap().count, 9);
        assert_eq!(stacks_of(&inventory, GIZMO), [(2, false), (1, false)]);
    }

    #[test]
    fn adding_zero_units_is_rejected_and_changes_nothing() {
        let mut inventory = Inventory::default();
        let gizmo = definition(GIZMO, "Flux Gizmo");
        inventory.add_units(&gizmo, 2).unwrap();
        let before = inventory.clone();

        let error = inventory.add_units(&gizmo, 0).unwrap_err();

        assert_eq!(
            error,
            InventoryError::ZeroUnits {
                form_key: GIZMO.to_owned()
            }
        );
        assert_eq!(inventory, before);
        assert_eq!(Inventory::default().add_units(&gizmo, 0), Err(error));
    }

    #[test]
    fn a_stack_that_would_overflow_is_rejected_and_unchanged() {
        let mut inventory = Inventory::default();
        let gizmo = definition(GIZMO, "Flux Gizmo");
        inventory.add_units(&gizmo, u32::MAX - 1).unwrap();
        let before = inventory.clone();

        let error = inventory.add_units(&gizmo, 2).unwrap_err();

        assert_eq!(
            error,
            InventoryError::CountOverflow {
                form_key: GIZMO.to_owned(),
                max: u32::MAX
            }
        );
        assert_eq!(inventory, before);
        inventory.add_units(&gizmo, 1).unwrap();
        assert_eq!(stacks_of(&inventory, GIZMO), [(u32::MAX, false)]);
    }

    #[test]
    fn moved_units_of_a_plain_stack_join_the_plain_stack_of_their_record() {
        let mut source = Inventory::default();
        let moved = stack_of(&mut source, 4);
        let mut inventory = Inventory::default();
        let held = stack_of(&mut inventory, 1);

        let joined = inventory.add_moved(source.item(moved).unwrap(), 3).unwrap();

        assert_eq!(joined, held);
        assert_eq!(stacks_of(&inventory, GIZMO), [(4, false)]);
    }

    #[test]
    fn moved_units_with_other_details_stay_a_stack_of_their_own_and_keep_them() {
        let mut source = Inventory::default();
        let moved = stack_of(&mut source, 2);
        source.item_mut(moved).unwrap().details = ItemDetails::Mod;
        let mut inventory = Inventory::default();
        let held = stack_of(&mut inventory, 1);

        let arrived = inventory.add_moved(source.item(moved).unwrap(), 2).unwrap();

        assert_ne!(arrived, held);
        assert_eq!(stacks_of(&inventory, GIZMO), [(1, false), (2, false)]);
        assert_eq!(inventory.item(arrived).unwrap().details, ItemDetails::Mod);
        assert_eq!(inventory.item(held).unwrap().details, ItemDetails::Misc);
    }

    #[test]
    fn picked_up_units_do_not_join_a_held_stack_with_other_details() {
        let mut inventory = Inventory::default();
        let held = stack_of(&mut inventory, 1);
        inventory.item_mut(held).unwrap().details = ItemDetails::Mod;

        let added = stack_of(&mut inventory, 3);

        assert_ne!(added, held);
        assert_eq!(stacks_of(&inventory, GIZMO), [(1, false), (3, false)]);
    }

    #[test]
    fn moved_units_join_an_equipped_stack_of_their_record_as_picked_up_units_do() {
        let mut source = Inventory::default();
        let moved = stack_of(&mut source, 2);
        let mut inventory = Inventory::default();
        let held = stack_of(&mut inventory, 1);
        inventory.item_mut(held).unwrap().equipped = true;
        let mut picked_up = inventory.clone();

        let joined = inventory.add_moved(source.item(moved).unwrap(), 2).unwrap();
        let picked = stack_of(&mut picked_up, 2);

        assert_eq!((joined, picked), (held, held));
        assert_eq!(inventory, picked_up);
        let stack = inventory.item(held).unwrap();
        assert_eq!(stack.count, 3);
        assert!(stack.equipped);
    }

    #[test]
    fn a_moved_legendary_stack_arrives_as_its_own_stack_with_its_data_and_no_player_state() {
        let mut source = Inventory::default();
        let id = stack_of(&mut source, 2);
        let stack = source.item_mut(id).unwrap();
        stack.legendary = true;
        stack.equipped = true;
        stack.favourite = Some(FavouriteSlot(2));
        stack.details = ItemDetails::Mod;
        let mut inventory = Inventory::default();
        stack_of(&mut inventory, 1);

        let arrived = inventory.add_moved(source.item(id).unwrap(), 2).unwrap();

        let arrived = inventory.item(arrived).unwrap();
        assert_eq!(stacks_of(&inventory, GIZMO), [(1, false), (2, true)]);
        assert_eq!(arrived.details, ItemDetails::Mod);
        assert!(!arrived.equipped && arrived.favourite.is_none());
    }

    #[test]
    fn moving_zero_units_is_rejected_and_changes_nothing() {
        let mut source = Inventory::default();
        let id = stack_of(&mut source, 2);
        let mut inventory = Inventory::default();

        assert_eq!(
            inventory.add_moved(source.item(id).unwrap(), 0),
            Err(InventoryError::ZeroUnits {
                form_key: GIZMO.to_owned()
            })
        );
        assert_eq!(inventory, Inventory::default());
    }

    fn stack_of(inventory: &mut Inventory, count: u32) -> ItemId {
        inventory
            .add_units(&definition(GIZMO, "Flux Gizmo"), count)
            .unwrap()
    }

    #[test]
    fn removing_some_units_shrinks_the_stack_and_keeps_equipped_and_favourite() {
        let mut inventory = Inventory::default();
        let id = stack_of(&mut inventory, 5);
        let stack = inventory.item_mut(id).unwrap();
        stack.equipped = true;
        stack.favourite = Some(FavouriteSlot(3));

        inventory.remove_units(id, 2).unwrap();

        let stack = inventory.item(id).unwrap();
        assert_eq!(stack.count, 3);
        assert!(stack.equipped);
        assert_eq!(stack.favourite, Some(FavouriteSlot(3)));
    }

    #[test]
    fn removing_every_unit_removes_the_stack_and_leaves_others_alone() {
        let mut inventory = Inventory::default();
        let other = inventory
            .add_units(&definition("0AA002:Test.esm", "Quill Sprocket"), 4)
            .unwrap();
        let id = stack_of(&mut inventory, 2);

        inventory.remove_units(id, 2).unwrap();

        assert!(inventory.item(id).is_none());
        assert_eq!(inventory.item(other).unwrap().count, 4);
        assert_eq!(inventory.items.len(), 1);
    }

    #[test]
    fn removing_from_a_missing_stack_is_rejected_and_changes_nothing() {
        let mut inventory = Inventory::default();
        stack_of(&mut inventory, 2);
        let before = inventory.clone();

        let error = inventory.remove_units(ItemId(99), 1).unwrap_err();

        assert_eq!(error, RemoveError::MissingStack(ItemId(99)));
        assert_eq!(inventory, before);
    }

    #[test]
    fn removing_more_units_than_held_is_rejected_and_changes_nothing() {
        let mut inventory = Inventory::default();
        let id = stack_of(&mut inventory, 2);
        let before = inventory.clone();

        let error = inventory.remove_units(id, 3).unwrap_err();

        assert_eq!(
            error,
            RemoveError::InsufficientUnits {
                id,
                requested: 3,
                available: 2
            }
        );
        assert_eq!(inventory, before);
    }
}
