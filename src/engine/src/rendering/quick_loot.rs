//! What the quick-loot list at the crosshair shows of a container and what E takes from it.
//! Scrolling and moving the selection are a later package: the list starts at the first stack
//! and selects it.

use crate::sim::inventory::{Inventory, InventoryItem};

/// The row the list selects: its first.
const SELECTED_ROW: usize = 0;

/// The stack E takes from: the selected row's; `None` for an empty container.
pub(crate) fn selected_stack(contents: &Inventory) -> Option<&InventoryItem> {
    contents.items.get(SELECTED_ROW)
}

/// How many units of `stack` one quick-loot take moves. Assumption, not yet measured in vanilla
/// (pending the vanilla capture job): the whole stack.
pub(crate) fn quick_take_units(stack: &InventoryItem) -> u32 {
    stack.count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::inventory::{InventoryCategory, ItemDetails};
    use crate::sim::pipboy::{ItemDefinition, ItemKind};

    fn definition(form_key: &str, name: &str) -> ItemDefinition {
        ItemDefinition {
            form_key: form_key.to_owned(),
            kind: ItemKind::Misc,
            editor_id: None,
            name: name.to_owned(),
            category: InventoryCategory::Misc,
            weight: 1.0,
            value: 1,
            details: ItemDetails::Misc,
        }
    }

    fn contents() -> Inventory {
        let mut contents = Inventory::default();
        contents
            .add_units(&definition("0AA001:Test.esm", "Spanner"), 3)
            .unwrap();
        contents
            .add_units(&definition("0AA002:Test.esm", "Gauge"), 1)
            .unwrap();
        contents
    }

    #[test]
    fn the_selected_stack_is_taken_whole() {
        let contents = contents();

        let stack = selected_stack(&contents).unwrap();

        assert_eq!(stack.name, "Spanner");
        assert_eq!(quick_take_units(stack), 3);
    }

    #[test]
    fn an_empty_container_has_nothing_to_take() {
        assert!(selected_stack(&Inventory::default()).is_none());
    }
}
