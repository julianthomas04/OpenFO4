//! What the quick-loot list at the crosshair shows of a container and what E takes from it.
//! Scrolling and moving the selection are a later package: the list starts at the first stack
//! and selects it.

use crate::sim::inventory::{Inventory, InventoryItem};

/// The row the list selects: its first.
const SELECTED_ROW: usize = 0;

/// One row of the list: a stack's name and unit count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuickLootRow {
    pub name: String,
    pub count: u32,
}

/// The container aimed at as the list shows it: its name and its stacks in store order, with
/// the selected one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuickLootView {
    pub name: String,
    pub rows: Vec<QuickLootRow>,
    pub selected: usize,
}

impl QuickLootView {
    pub(crate) fn of(name: &str, contents: &Inventory) -> Self {
        Self {
            name: name.to_owned(),
            rows: contents
                .items
                .iter()
                .map(|stack| QuickLootRow {
                    name: stack.name.clone(),
                    count: stack.count,
                })
                .collect(),
            selected: SELECTED_ROW,
        }
    }
}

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
    use crate::sim::inventory::{ItemDefinition, ItemKind};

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
    fn the_view_lists_every_stack_in_store_order_and_selects_the_first() {
        let view = QuickLootView::of("Toolbox", &contents());

        assert_eq!(view.name, "Toolbox");
        assert_eq!(
            view.rows,
            [
                QuickLootRow {
                    name: "Spanner".to_owned(),
                    count: 3
                },
                QuickLootRow {
                    name: "Gauge".to_owned(),
                    count: 1
                },
            ]
        );
        assert_eq!(view.selected, 0);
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
